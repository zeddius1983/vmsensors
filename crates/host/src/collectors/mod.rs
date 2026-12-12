//! Pluggable Linux telemetry collectors.

pub mod cpufreq;
pub mod hwmon;
pub mod proc_stat;
pub mod zensmu;

use anyhow::Result;
use vmsensors_protocol::{CpuCore, CpuPackage, TelemetryFrame};

/// Interface implemented by each host telemetry source.
pub trait Collector: Send {
    /// Short identifier for logging and diagnostics.
    fn name(&self) -> &'static str;

    /// Populates or enriches `frame` with the latest metrics from this source.
    fn collect(&mut self, frame: &mut TelemetryFrame) -> Result<()>;
}

/// Returns a mutable reference to `frame.cpu_package`, initializing it if absent.
pub fn ensure_package(frame: &mut TelemetryFrame) -> &mut CpuPackage {
    frame.cpu_package.get_or_insert_with(CpuPackage::default)
}

/// Finds or inserts a [`CpuCore`] entry for `id`, keeping `frame.cpu_cores` sorted by `id`.
pub fn upsert_core(frame: &mut TelemetryFrame, id: u32) -> &mut CpuCore {
    match frame.cpu_cores.binary_search_by_key(&id, |c| c.id) {
        Ok(idx) => &mut frame.cpu_cores[idx],
        Err(idx) => {
            frame.cpu_cores.insert(
                idx,
                CpuCore {
                    id,
                    ..Default::default()
                },
            );
            &mut frame.cpu_cores[idx]
        }
    }
}
