//! `cpufreq` collector reading `/sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq`.
//!
//! When `skip_isolated` is enabled (the default), cores listed in `nohz_full` or `isolated`
//! are skipped so `amd-pstate-epp` / `acpi-cpufreq` sysfs reads never send IPIs to isolated VM cores.

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::{Context, Result};
use vmsensors_protocol::TelemetryFrame;

use crate::config::CpuFreqConfig;

use super::{ensure_package, upsert_core, Collector};

/// Reads per-core CPU frequencies (kHz -> MHz) from Linux `sysfs`.
pub struct CpuFreqCollector {
    cpu_root: PathBuf,
    skip_isolated: bool,
    discovered: Option<Vec<(u32, PathBuf)>>,
}

impl Default for CpuFreqCollector {
    fn default() -> Self {
        Self::new(&CpuFreqConfig::default())
    }
}

impl CpuFreqCollector {
    #[must_use]
    pub fn new(config: &CpuFreqConfig) -> Self {
        Self::with_root(
            PathBuf::from("/sys/devices/system/cpu"),
            config.skip_isolated,
        )
    }

    #[must_use]
    pub fn with_root(cpu_root: PathBuf, skip_isolated: bool) -> Self {
        Self {
            cpu_root,
            skip_isolated,
            discovered: None,
        }
    }

    fn load_isolated_cores(&self) -> HashSet<u32> {
        let mut isolated = HashSet::new();
        for file in ["isolated", "nohz_full"] {
            let path = self.cpu_root.join(file);
            if let Ok(raw) = std::fs::read_to_string(path) {
                isolated.extend(parse_cpu_list(&raw));
            }
        }
        isolated
    }

    fn discover(&self) -> Result<Vec<(u32, PathBuf)>> {
        let isolated = if self.skip_isolated {
            self.load_isolated_cores()
        } else {
            HashSet::new()
        };

        let mut entries = Vec::new();
        let read_dir = std::fs::read_dir(&self.cpu_root)
            .with_context(|| format!("failed to read {}", self.cpu_root.display()))?;

        for entry in read_dir.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let Some(core_id) = name_str
                .strip_prefix("cpu")
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };

            if isolated.contains(&core_id) {
                continue;
            }

            let freq_path = entry.path().join("cpufreq").join("scaling_cur_freq");
            if freq_path.is_file() {
                entries.push((core_id, freq_path));
            }
        }

        entries.sort_by_key(|(id, _)| *id);
        Ok(entries)
    }
}

/// Parses Linux sysfs CPU list syntax such as `"0-7,16-23"` or `"2,4-5"`.
pub fn parse_cpu_list(raw: &str) -> HashSet<u32> {
    let mut set = HashSet::new();
    for part in raw.trim().split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start, end)) = part.split_once('-') {
            if let (Ok(s), Ok(e)) = (start.trim().parse::<u32>(), end.trim().parse::<u32>()) {
                if s <= e {
                    set.extend(s..=e);
                }
            }
        } else if let Ok(cpu) = part.parse::<u32>() {
            set.insert(cpu);
        }
    }
    set
}

impl Collector for CpuFreqCollector {
    fn name(&self) -> &'static str {
        "cpufreq"
    }

    fn collect(&mut self, frame: &mut TelemetryFrame) -> Result<()> {
        if self.discovered.is_none() {
            self.discovered = Some(self.discover()?);
        }

        let mut peak_mhz: Option<u32> = None;

        if let Some(entries) = &self.discovered {
            for (core_id, path) in entries {
                let Ok(raw) = std::fs::read_to_string(path) else {
                    continue;
                };
                let Ok(khz) = raw.trim().parse::<u64>() else {
                    continue;
                };
                let mhz = (khz / 1000) as u32;
                upsert_core(frame, *core_id).freq_mhz = Some(mhz);
                peak_mhz = Some(peak_mhz.map_or(mhz, |cur| cur.max(mhz)));
            }
        }

        if let Some(peak) = peak_mhz {
            let pkg = ensure_package(frame);
            if pkg.peak_freq_mhz.is_none() {
                pkg.peak_freq_mhz = Some(peak);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_cpu_list_ranges() {
        let parsed = parse_cpu_list("0-3,8,16-17\n");
        let expected: HashSet<u32> = [0, 1, 2, 3, 8, 16, 17].into_iter().collect();
        assert_eq!(parsed, expected);
        assert!(parse_cpu_list("\n").is_empty());
    }

    #[test]
    fn reads_scaling_cur_freq_and_skips_nohz_full_cores() {
        let dir = tempfile::tempdir().unwrap();
        for (id, freq) in [(0, "5425000"), (1, "4800123"), (8, "4200000")] {
            let cpu_dir = dir.path().join(format!("cpu{id}/cpufreq"));
            std::fs::create_dir_all(&cpu_dir).unwrap();
            std::fs::write(cpu_dir.join("scaling_cur_freq"), format!("{freq}\n")).unwrap();
        }
        std::fs::write(dir.path().join("nohz_full"), "0-1\n").unwrap();

        let mut collector = CpuFreqCollector::with_root(dir.path().to_path_buf(), true);
        let mut frame = TelemetryFrame::new(1000);
        collector.collect(&mut frame).unwrap();

        assert_eq!(frame.cpu_cores.len(), 1);
        assert_eq!(frame.cpu_cores[0].id, 8);
        assert_eq!(frame.cpu_cores[0].freq_mhz, Some(4200));
        assert_eq!(frame.cpu_package.unwrap().peak_freq_mhz, Some(4200));
    }

    #[test]
    fn includes_all_cores_when_skip_isolated_is_false() {
        let dir = tempfile::tempdir().unwrap();
        for (id, freq) in [(0, "5425000"), (1, "4800123")] {
            let cpu_dir = dir.path().join(format!("cpu{id}/cpufreq"));
            std::fs::create_dir_all(&cpu_dir).unwrap();
            std::fs::write(cpu_dir.join("scaling_cur_freq"), format!("{freq}\n")).unwrap();
        }
        std::fs::write(dir.path().join("nohz_full"), "0\n").unwrap();

        let mut collector = CpuFreqCollector::with_root(dir.path().to_path_buf(), false);
        let mut frame = TelemetryFrame::new(1000);
        collector.collect(&mut frame).unwrap();

        assert_eq!(frame.cpu_cores.len(), 2);
        assert_eq!(frame.cpu_cores[0].id, 0);
        assert_eq!(frame.cpu_cores[0].freq_mhz, Some(5425));
        assert_eq!(frame.cpu_cores[1].id, 1);
        assert_eq!(frame.cpu_cores[1].freq_mhz, Some(4800));
        assert_eq!(frame.cpu_package.unwrap().peak_freq_mhz, Some(5425));
    }
}
