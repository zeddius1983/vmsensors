//! `/proc/stat` collector for aggregate and per-core CPU utilization.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use vmsensors_protocol::TelemetryFrame;

use super::{ensure_package, upsert_core, Collector};

#[derive(Debug, Clone, Copy, Default)]
struct CpuTimes {
    idle: u64,
    total: u64,
}

impl CpuTimes {
    fn usage_pct(prev: Self, curr: Self) -> Option<f32> {
        let total_delta = curr.total.saturating_sub(prev.total);
        if total_delta == 0 {
            return None;
        }
        let idle_delta = curr.idle.saturating_sub(prev.idle).min(total_delta);
        let busy_delta = total_delta - idle_delta;
        let pct = (busy_delta as f64 / total_delta as f64) * 100.0;
        Some((pct as f32).clamp(0.0, 100.0))
    }
}

/// Computes per-core and aggregate CPU load percentages from `/proc/stat` jiffy deltas.
pub struct ProcStatCollector {
    path: PathBuf,
    prev_total: Option<CpuTimes>,
    prev_cores: HashMap<u32, CpuTimes>,
}

impl Default for ProcStatCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcStatCollector {
    #[must_use]
    pub fn new() -> Self {
        Self::with_path(PathBuf::from("/proc/stat"))
    }

    #[must_use]
    pub fn with_path(path: PathBuf) -> Self {
        Self {
            path,
            prev_total: None,
            prev_cores: HashMap::new(),
        }
    }
}

impl Collector for ProcStatCollector {
    fn name(&self) -> &'static str {
        "proc_stat"
    }

    fn collect(&mut self, frame: &mut TelemetryFrame) -> Result<()> {
        let content = std::fs::read_to_string(&self.path)
            .with_context(|| format!("failed to read {}", self.path.display()))?;

        for line in content.lines() {
            if !line.starts_with("cpu") {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(label) = parts.next() else {
                continue;
            };
            let Some(times) = parse_cpu_times(parts) else {
                continue;
            };

            if label == "cpu" {
                if let Some(prev) = self.prev_total {
                    if let Some(pct) = CpuTimes::usage_pct(prev, times) {
                        ensure_package(frame).load_pct = Some(round1(pct));
                    }
                }
                self.prev_total = Some(times);
            } else if let Some(core_id) = label
                .strip_prefix("cpu")
                .and_then(|s| s.parse::<u32>().ok())
            {
                if let Some(&prev) = self.prev_cores.get(&core_id) {
                    if let Some(pct) = CpuTimes::usage_pct(prev, times) {
                        upsert_core(frame, core_id).load_pct = Some(round1(pct));
                    }
                }
                self.prev_cores.insert(core_id, times);
            }
        }

        Ok(())
    }
}

fn parse_cpu_times<'a>(fields: impl Iterator<Item = &'a str>) -> Option<CpuTimes> {
    let mut vals = [0u64; 10];
    let mut count = 0usize;
    for (i, field) in fields.take(10).enumerate() {
        vals[i] = field.parse::<u64>().ok()?;
        count += 1;
    }
    if count < 4 {
        return None;
    }
    // Linux /proc/stat columns:
    // 0:user 1:nice 2:system 3:idle 4:iowait 5:irq 6:softirq 7:steal 8:guest 9:guest_nice
    let idle = vals[3].saturating_add(vals[4]);
    let total = vals[..count.min(8)]
        .iter()
        .copied()
        .fold(0u64, u64::saturating_add);
    Some(CpuTimes { idle, total })
}

fn round1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_aggregate_and_per_core_deltas() {
        let dir = tempfile::tempdir().unwrap();
        let stat_path = dir.path().join("stat");

        std::fs::write(
            &stat_path,
            "cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0 0 0\ncpu1 50 0 50 400 0 0 0 0 0 0\nintr 123\n",
        )
        .unwrap();

        let mut collector = ProcStatCollector::with_path(stat_path.clone());
        let mut first = TelemetryFrame::new(1000);
        collector.collect(&mut first).unwrap();
        // First sample establishes baseline without emitting lifetime average.
        assert!(first.cpu_package.is_none());
        assert!(first.cpu_cores.is_empty());

        // Second sample: total +1000 (busy +250, idle +750 => 25.0%),
        // cpu0 +500 (busy +250, idle +250 => 50.0%), cpu1 +500 (busy 0, idle +500 => 0.0%).
        std::fs::write(
            &stat_path,
            "cpu  300 0 150 1550 0 0 0 0 0 0\ncpu0 250 0 100 650 0 0 0 0 0 0\ncpu1 50 0 50 900 0 0 0 0 0 0\n",
        )
        .unwrap();

        let mut second = TelemetryFrame::new(2000);
        collector.collect(&mut second).unwrap();
        assert_eq!(second.cpu_package.as_ref().unwrap().load_pct, Some(25.0));
        assert_eq!(second.cpu_cores.len(), 2);
        assert_eq!(second.cpu_cores[0].id, 0);
        assert_eq!(second.cpu_cores[0].load_pct, Some(50.0));
        assert_eq!(second.cpu_cores[1].id, 1);
        assert_eq!(second.cpu_cores[1].load_pct, Some(0.0));
    }
}
