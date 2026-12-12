//! `/sys/class/hwmon` collector for storage temps, fans, motherboard temps, voltages, and power.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use glob::Pattern;
use vmsensors_protocol::{SensorKind, SensorReading, TelemetryFrame};

use crate::config::HwmonConfig;

use super::Collector;

#[derive(Debug, Clone)]
struct HwmonSensorEntry {
    id: String,
    chip: String,
    label: String,
    kind: SensorKind,
    input_path: PathBuf,
    scale: f64,
}

/// Scans `/sys/class/hwmon/hwmon*`, caches discovered sensor paths, and reads current values.
pub struct HwmonCollector {
    hwmon_root: PathBuf,
    config: HwmonConfig,
    allow_patterns: Vec<Pattern>,
    deny_patterns: Vec<Pattern>,
    entries: Vec<HwmonSensorEntry>,
    last_scan: Option<Instant>,
}

impl HwmonCollector {
    #[must_use]
    pub fn new(config: HwmonConfig) -> Self {
        Self::with_root(PathBuf::from("/sys/class/hwmon"), config)
    }

    #[must_use]
    pub fn with_root(hwmon_root: PathBuf, config: HwmonConfig) -> Self {
        let allow_patterns = config
            .allow
            .iter()
            .filter_map(|p| Pattern::new(p).ok())
            .collect();
        let deny_patterns = config
            .deny
            .iter()
            .filter_map(|p| Pattern::new(p).ok())
            .collect();

        Self {
            hwmon_root,
            config,
            allow_patterns,
            deny_patterns,
            entries: Vec::new(),
            last_scan: None,
        }
    }

    fn needs_rescan(&self) -> bool {
        match self.last_scan {
            None => true,
            Some(ts) => {
                self.config.rescan_secs > 0
                    && ts.elapsed() >= Duration::from_secs(self.config.rescan_secs)
            }
        }
    }

    fn is_allowed(&self, id: &str) -> bool {
        if !self.allow_patterns.is_empty() && !self.allow_patterns.iter().any(|p| p.matches(id)) {
            return false;
        }
        if self.deny_patterns.iter().any(|p| p.matches(id)) {
            return false;
        }
        true
    }

    fn scan(&mut self) -> Result<()> {
        let mut hwmon_dirs: Vec<PathBuf> = std::fs::read_dir(&self.hwmon_root)
            .with_context(|| format!("failed to read {}", self.hwmon_root.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("hwmon"))
            })
            .collect();

        hwmon_dirs.sort();

        // Read chip names first to detect duplicates (e.g. multiple nvme drives).
        let mut chips: Vec<(PathBuf, String)> = Vec::new();
        let mut chip_counts: HashMap<String, usize> = HashMap::new();

        for dir in hwmon_dirs {
            let name_path = dir.join("name");
            let Ok(raw_name) = std::fs::read_to_string(&name_path) else {
                continue;
            };
            let chip = raw_name.trim().to_string();
            if chip.is_empty() {
                continue;
            }
            *chip_counts.entry(chip.clone()).or_insert(0) += 1;
            chips.push((dir, chip));
        }

        let mut discovered = Vec::new();

        for (dir, chip) in chips {
            let is_storage_chip = chip == "nvme" || chip == "drivetemp";
            let duplicate_chip = chip_counts[&chip] > 1;
            let prefix = device_prefix(&dir, &chip, is_storage_chip, duplicate_chip);

            let Ok(files) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut file_names: Vec<String> = files
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            file_names.sort();

            for fname in file_names {
                let Some((channel, kind, scale)) = classify_hwmon_file(&chip, &fname) else {
                    continue;
                };

                let label_path = dir.join(format!("{channel}_label"));
                let raw_label = std::fs::read_to_string(&label_path)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                // Use lowercase label slug for storage devices (e.g. "nvme0:composite"),
                // and channel name for standard chips (e.g. "nct6775:fan1").
                let id_suffix = if is_storage_chip {
                    raw_label
                        .as_deref()
                        .map(slugify)
                        .unwrap_or_else(|| channel.clone())
                } else {
                    channel.clone()
                };
                let id = format!("{prefix}:{id_suffix}");

                if !self.is_allowed(&id) {
                    continue;
                }

                let label = if let Some(custom) = self.config.labels.get(&id) {
                    custom.clone()
                } else if is_storage_chip {
                    match &raw_label {
                        Some(l) => format!("{prefix} {l}"),
                        None => format!("{prefix} {channel}"),
                    }
                } else {
                    raw_label.unwrap_or_else(|| format!("{prefix} {channel}"))
                };

                discovered.push(HwmonSensorEntry {
                    id,
                    chip: chip.clone(),
                    label,
                    kind,
                    input_path: dir.join(&fname),
                    scale,
                });
            }
        }

        self.entries = discovered;
        self.last_scan = Some(Instant::now());
        Ok(())
    }
}

impl Collector for HwmonCollector {
    fn name(&self) -> &'static str {
        "hwmon"
    }

    fn collect(&mut self, frame: &mut TelemetryFrame) -> Result<()> {
        if self.needs_rescan() {
            self.scan()?;
        }

        for entry in &self.entries {
            let Ok(raw) = std::fs::read_to_string(&entry.input_path) else {
                continue;
            };
            let Ok(val) = raw.trim().parse::<f64>() else {
                continue;
            };
            let scaled = (val / entry.scale * 100.0).round() / 100.0;
            frame.sensors.push(SensorReading {
                id: entry.id.clone(),
                chip: entry.chip.clone(),
                label: entry.label.clone(),
                kind: entry.kind,
                value: scaled,
            });
        }

        Ok(())
    }
}

fn classify_hwmon_file(chip: &str, fname: &str) -> Option<(String, SensorKind, f64)> {
    let channel = if let Some(ch) = fname.strip_suffix("_input") {
        ch
    } else {
        let ch = fname.strip_suffix("_average")?;
        if !ch.starts_with("power") {
            return None;
        }
        ch
    };

    if channel.starts_with("temp") {
        let kind = if chip == "nvme" || chip == "drivetemp" {
            SensorKind::StorageTemp
        } else {
            SensorKind::Temperature
        };
        // millidegrees C -> degrees C
        Some((channel.to_string(), kind, 1000.0))
    } else if channel.starts_with("fan") {
        // RPM
        Some((channel.to_string(), SensorKind::FanRpm, 1.0))
    } else if channel.starts_with("in") {
        // millivolts
        Some((channel.to_string(), SensorKind::VoltageMv, 1.0))
    } else if channel.starts_with("power") {
        // microwatts -> watts
        Some((channel.to_string(), SensorKind::PowerW, 1_000_000.0))
    } else {
        None
    }
}

fn device_prefix(dir: &Path, chip: &str, is_storage_chip: bool, duplicate_chip: bool) -> String {
    if !is_storage_chip && !duplicate_chip {
        return chip.to_string();
    }

    // Prefer persistent sysfs `device` symlink identity (e.g., `../../nvme0` -> `"nvme0"`,
    // SCSI `0:0:0:0` -> `"drivetemp_0_0_0_0"`, I2C `1-0050` -> `"spd5118_1_0050"`).
    if let Ok(target) = std::fs::read_link(dir.join("device")) {
        if let Some(dev_name) = target.file_name().and_then(|n| n.to_str()) {
            let slug = slugify(dev_name);
            if !slug.is_empty() {
                if slug.starts_with(chip) {
                    return slug;
                }
                return format!("{chip}_{slug}");
            }
        }
    }

    // Fallback to the stable hwmon directory index (`hwmon1` -> `<chip>1`) rather than
    // positional scan order so removing an earlier device never renumbers remaining ones.
    if let Some(hwmon_idx) = dir
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("hwmon"))
        .filter(|s| !s.is_empty())
    {
        return format!("{chip}{hwmon_idx}");
    }

    chip.to_string()
}

fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_underscore = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    out.trim_end_matches('_').to_string()
}

#[allow(dead_code)]
fn _path_exists(p: &Path) -> bool {
    p.exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_classifies_filters_and_labels_hwmon() {
        let dir = tempfile::tempdir().unwrap();

        // hwmon0: nvme
        let h0 = dir.path().join("hwmon0");
        std::fs::create_dir_all(&h0).unwrap();
        std::fs::write(h0.join("name"), "nvme\n").unwrap();
        std::fs::write(h0.join("temp1_label"), "Composite\n").unwrap();
        std::fs::write(h0.join("temp1_input"), "41000\n").unwrap();

        // hwmon1: nct6775
        let h1 = dir.path().join("hwmon1");
        std::fs::create_dir_all(&h1).unwrap();
        std::fs::write(h1.join("name"), "nct6775\n").unwrap();
        std::fs::write(h1.join("fan1_input"), "1120\n").unwrap();
        std::fs::write(h1.join("fan2_input"), "0\n").unwrap();
        std::fs::write(h1.join("temp2_label"), "Motherboard\n").unwrap();
        std::fs::write(h1.join("temp2_input"), "34500\n").unwrap();
        std::fs::write(h1.join("in0_label"), "Vcore\n").unwrap();
        std::fs::write(h1.join("in0_input"), "1240\n").unwrap();

        let mut labels = HashMap::new();
        labels.insert("nct6775:fan1".to_string(), "CPU Fan".to_string());

        let cfg = HwmonConfig {
            allow: Vec::new(),
            deny: vec!["nct6775:fan2".to_string()],
            labels,
            rescan_secs: 30,
        };

        let mut collector = HwmonCollector::with_root(dir.path().to_path_buf(), cfg);
        let mut frame = TelemetryFrame::new(1000);
        collector.collect(&mut frame).unwrap();

        assert_eq!(frame.sensors.len(), 4);

        let nvme = frame
            .sensors
            .iter()
            .find(|s| s.id == "nvme0:composite")
            .expect("nvme0:composite");
        assert_eq!(nvme.kind, SensorKind::StorageTemp);
        assert_eq!(nvme.label, "nvme0 Composite");
        assert_eq!(nvme.value, 41.0);

        let fan1 = frame
            .sensors
            .iter()
            .find(|s| s.id == "nct6775:fan1")
            .expect("nct6775:fan1");
        assert_eq!(fan1.kind, SensorKind::FanRpm);
        assert_eq!(fan1.label, "CPU Fan");
        assert_eq!(fan1.value, 1120.0);

        assert!(frame.sensors.iter().all(|s| s.id != "nct6775:fan2"));

        let mobo = frame
            .sensors
            .iter()
            .find(|s| s.id == "nct6775:temp2")
            .expect("nct6775:temp2");
        assert_eq!(mobo.kind, SensorKind::Temperature);
        assert_eq!(mobo.label, "Motherboard");
        assert_eq!(mobo.value, 34.5);

        let vcore = frame
            .sensors
            .iter()
            .find(|s| s.id == "nct6775:in0")
            .expect("nct6775:in0");
        assert_eq!(vcore.kind, SensorKind::VoltageMv);
        assert_eq!(vcore.value, 1240.0);
    }

    #[cfg(unix)]
    #[test]
    fn preserves_storage_device_id_when_earlier_drive_disappears() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let h0 = dir.path().join("hwmon0");
        let h1 = dir.path().join("hwmon1");
        std::fs::create_dir_all(&h0).unwrap();
        std::fs::create_dir_all(&h1).unwrap();

        symlink("../../nvme0", h0.join("device")).unwrap();
        std::fs::write(h0.join("name"), "nvme\n").unwrap();
        std::fs::write(h0.join("temp1_label"), "Composite\n").unwrap();
        std::fs::write(h0.join("temp1_input"), "40000\n").unwrap();

        symlink("../../nvme1", h1.join("device")).unwrap();
        std::fs::write(h1.join("name"), "nvme\n").unwrap();
        std::fs::write(h1.join("temp1_label"), "Composite\n").unwrap();
        std::fs::write(h1.join("temp1_input"), "35000\n").unwrap();

        let cfg = HwmonConfig {
            rescan_secs: 0,
            ..Default::default()
        };
        let mut collector = HwmonCollector::with_root(dir.path().to_path_buf(), cfg);

        let mut frame1 = TelemetryFrame::new(1000);
        collector.collect(&mut frame1).unwrap();
        assert_eq!(frame1.sensors.len(), 2);
        assert_eq!(frame1.sensors[0].id, "nvme0:composite");
        assert_eq!(frame1.sensors[1].id, "nvme1:composite");

        // Remove drive 0 and force a rescan: drive 1 must remain `nvme1:composite`.
        std::fs::remove_dir_all(&h0).unwrap();
        collector.scan().unwrap();

        let mut frame2 = TelemetryFrame::new(2000);
        collector.collect(&mut frame2).unwrap();
        assert_eq!(frame2.sensors.len(), 1);
        assert_eq!(frame2.sensors[0].id, "nvme1:composite");
        assert_eq!(frame2.sensors[0].value, 35.0);
    }
}
