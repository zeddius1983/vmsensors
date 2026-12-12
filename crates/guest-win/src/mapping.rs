//! Perflib v2 GUIDs, counter IDs, integer scaling, and telemetry-to-counter mapping.
//!
//! All GUIDs and counter IDs in this module must stay strictly synchronized with
//! `manifest/vmsensors.man` (verified by unit tests).

use std::time::{Duration, Instant};

use vmsensors_protocol::{CpuCore, CpuPackage, SensorKind, TelemetryFrame};

/// Canonical string forms of the GUIDs defined in `manifest/vmsensors.man`.
pub mod guids {
    pub const PROVIDER_STR: &str = "{6f8b3c10-4e2a-4b91-9a10-5c8e2f4a0000}";
    pub const CPU_PACKAGE_STR: &str = "{6f8b3c10-4e2a-4b91-9a10-5c8e2f4a0001}";
    pub const CPU_CORE_STR: &str = "{6f8b3c10-4e2a-4b91-9a10-5c8e2f4a0002}";
    pub const STORAGE_STR: &str = "{6f8b3c10-4e2a-4b91-9a10-5c8e2f4a0003}";
    pub const FANS_STR: &str = "{6f8b3c10-4e2a-4b91-9a10-5c8e2f4a0004}";
    pub const SENSORS_STR: &str = "{6f8b3c10-4e2a-4b91-9a10-5c8e2f4a0005}";
}

/// Counter IDs for the `Host CPU Package` counter set.
pub mod cpu_package_ids {
    pub const LOAD_PCT: u32 = 1;
    pub const TEMP_DECI_C: u32 = 2;
    pub const POWER_MW: u32 = 3;
    pub const PPT_MW: u32 = 4;
    pub const TDC_MA: u32 = 5;
    pub const EDC_MA: u32 = 6;
    pub const SOC_POWER_MW: u32 = 7;
    pub const PEAK_FREQ_MHZ: u32 = 8;
}

/// Counter IDs for the `Host CPU Core` counter set.
pub mod cpu_core_ids {
    pub const FREQ_MHZ: u32 = 1;
    pub const EFF_FREQ_MHZ: u32 = 2;
    pub const TEMP_DECI_C: u32 = 3;
    pub const LOAD_PCT: u32 = 4;
    pub const VOLTAGE_MV: u32 = 5;
    pub const POWER_MW: u32 = 6;
}

/// Counter IDs for the `Host Storage` counter set.
pub mod storage_ids {
    pub const TEMP_DECI_C: u32 = 1;
}

/// Counter IDs for the `Host Fans` counter set.
pub mod fan_ids {
    pub const SPEED_RPM: u32 = 1;
}

/// Counter IDs for the `Host Sensors` counter set.
pub mod sensor_ids {
    pub const TEMP_DECI_C: u32 = 1;
    pub const VOLTAGE_MV: u32 = 2;
    pub const POWER_MW: u32 = 3;
}

/// Scaled integer values for `Host CPU Package`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScaledCpuPackage {
    pub load_pct: u32,
    pub temp_deci_c: u32,
    pub power_mw: u32,
    pub ppt_mw: u32,
    pub tdc_ma: u32,
    pub edc_ma: u32,
    pub soc_power_mw: u32,
    pub peak_freq_mhz: u32,
}

/// Scaled integer values for a single `Host CPU Core` instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaledCpuCore {
    pub id: u32,
    pub instance_name: String,
    pub freq_mhz: u32,
    pub eff_freq_mhz: u32,
    pub temp_deci_c: u32,
    pub load_pct: u32,
    pub voltage_mv: u32,
    pub power_mw: u32,
}

/// Scaled instance for `Host Storage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaledStorage {
    pub id: String,
    pub instance_name: String,
    pub temp_deci_c: u32,
}

/// Scaled instance for `Host Fans`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaledFan {
    pub id: String,
    pub instance_name: String,
    pub speed_rpm: u32,
}

/// Scaled instance for `Host Sensors`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaledSensor {
    pub id: String,
    pub instance_name: String,
    pub temp_deci_c: u32,
    pub voltage_mv: u32,
    pub power_mw: u32,
}

/// Complete Perflib-ready projection of a [`TelemetryFrame`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CounterSnapshot {
    pub cpu_package: ScaledCpuPackage,
    pub cpu_cores: Vec<ScaledCpuCore>,
    pub storage: Vec<ScaledStorage>,
    pub fans: Vec<ScaledFan>,
    pub sensors: Vec<ScaledSensor>,
}

impl CounterSnapshot {
    /// Projects a wire [`TelemetryFrame`] into scaled integer Perflib v2 counter values.
    #[must_use]
    pub fn from_frame(frame: &TelemetryFrame) -> Self {
        let cpu_package = frame
            .cpu_package
            .as_ref()
            .map(scale_cpu_package)
            .unwrap_or_default();

        let cpu_cores = frame.cpu_cores.iter().map(scale_cpu_core).collect();

        let mut storage = Vec::new();
        let mut fans = Vec::new();
        let mut sensors = Vec::new();

        for reading in &frame.sensors {
            let instance_name = sanitize_instance_name(&reading.label, &reading.id);
            match reading.kind {
                SensorKind::StorageTemp => storage.push(ScaledStorage {
                    id: reading.id.clone(),
                    instance_name,
                    temp_deci_c: scale_f64_to_u32(reading.value, 10.0),
                }),
                SensorKind::FanRpm => fans.push(ScaledFan {
                    id: reading.id.clone(),
                    instance_name,
                    speed_rpm: scale_f64_to_u32(reading.value, 1.0),
                }),
                SensorKind::Temperature => sensors.push(ScaledSensor {
                    id: reading.id.clone(),
                    instance_name,
                    temp_deci_c: scale_f64_to_u32(reading.value, 10.0),
                    voltage_mv: 0,
                    power_mw: 0,
                }),
                SensorKind::VoltageMv => sensors.push(ScaledSensor {
                    id: reading.id.clone(),
                    instance_name,
                    temp_deci_c: 0,
                    voltage_mv: scale_f64_to_u32(reading.value, 1.0),
                    power_mw: 0,
                }),
                SensorKind::PowerW => sensors.push(ScaledSensor {
                    id: reading.id.clone(),
                    instance_name,
                    temp_deci_c: 0,
                    voltage_mv: 0,
                    power_mw: scale_f64_to_u32(reading.value, 1000.0),
                }),
            }
        }

        Self {
            cpu_package,
            cpu_cores,
            storage,
            fans,
            sensors,
        }
    }
}

/// Tracks whether the latest telemetry frame has exceeded the configured staleness window.
#[derive(Debug)]
pub struct StalenessTracker {
    timeout: Duration,
    last_frame_at: Option<Instant>,
    is_stale: bool,
}

impl StalenessTracker {
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            last_frame_at: None,
            is_stale: true,
        }
    }

    /// Records receipt of a fresh frame at `now`.
    pub fn mark_fresh(&mut self, now: Instant) {
        self.last_frame_at = Some(now);
        self.is_stale = false;
    }

    /// Returns `true` exactly once when transitioning from fresh to stale at `now`.
    pub fn check_transition_to_stale(&mut self, now: Instant) -> bool {
        if self.is_stale {
            return false;
        }
        let expired = self
            .last_frame_at
            .is_some_and(|ts| now.saturating_duration_since(ts) >= self.timeout);
        if expired {
            self.is_stale = true;
            true
        } else {
            false
        }
    }

    #[must_use]
    pub fn is_stale(&self) -> bool {
        self.is_stale
    }
}

/// Computes the next exponential reconnect backoff delay capped at `max`.
#[must_use]
pub fn next_backoff(current: Duration, max: Duration) -> Duration {
    current.saturating_mul(2).min(max)
}

fn scale_cpu_package(pkg: &CpuPackage) -> ScaledCpuPackage {
    ScaledCpuPackage {
        load_pct: pkg
            .load_pct
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 1.0)),
        temp_deci_c: pkg
            .temp_c
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 10.0)),
        power_mw: pkg
            .power_w
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 1000.0)),
        ppt_mw: pkg
            .ppt_w
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 1000.0)),
        tdc_ma: pkg
            .tdc_a
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 1000.0)),
        edc_ma: pkg
            .edc_a
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 1000.0)),
        soc_power_mw: pkg
            .soc_power_w
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 1000.0)),
        peak_freq_mhz: pkg.peak_freq_mhz.unwrap_or(0),
    }
}

fn scale_cpu_core(core: &CpuCore) -> ScaledCpuCore {
    ScaledCpuCore {
        id: core.id,
        instance_name: format!("Core {:02}", core.id),
        freq_mhz: core.freq_mhz.unwrap_or(0),
        eff_freq_mhz: core.eff_freq_mhz.unwrap_or(0),
        temp_deci_c: core
            .temp_c
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 10.0)),
        load_pct: core
            .load_pct
            .map_or(0, |v| scale_f64_to_u32(f64::from(v), 1.0)),
        voltage_mv: core.voltage_mv.unwrap_or(0),
        power_mw: core.power_mw.unwrap_or(0),
    }
}

/// Scales a floating-point sensor value into a non-negative `u32` counter value.
///
/// NaN, infinite, and negative readings clamp safely to `0`.
#[must_use]
pub fn scale_f64_to_u32(val: f64, multiplier: f64) -> u32 {
    if !val.is_finite() || val <= 0.0 {
        return 0;
    }
    let scaled = (val * multiplier).round();
    if scaled >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        scaled as u32
    }
}

/// Sanitizes a Perflib instance name (avoiding `#`, `/`, `\`, `(`, `)` which PDH treats specially).
#[must_use]
pub fn sanitize_instance_name(label: &str, fallback_id: &str) -> String {
    let source = if label.trim().is_empty() {
        fallback_id
    } else {
        label.trim()
    };

    let cleaned: String = source
        .chars()
        .map(|ch| match ch {
            '#' | '/' | '\\' | '(' | ')' => '_',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();

    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Sensor".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vmsensors_protocol::SensorReading;

    #[test]
    fn manifest_xml_matches_rust_guids() {
        let manifest = include_str!("../../../manifest/vmsensors.man");
        assert!(manifest.contains(guids::PROVIDER_STR));
        assert!(manifest.contains(guids::CPU_PACKAGE_STR));
        assert!(manifest.contains(guids::CPU_CORE_STR));
        assert!(manifest.contains(guids::STORAGE_STR));
        assert!(manifest.contains(guids::FANS_STR));
        assert!(manifest.contains(guids::SENSORS_STR));
    }

    #[test]
    fn scales_and_routes_telemetry_frame() {
        let frame = TelemetryFrame {
            v: 1,
            ts_ms: 1000,
            cpu_package: Some(CpuPackage {
                load_pct: Some(18.6),
                temp_c: Some(54.2),
                power_w: Some(68.5),
                ppt_w: Some(68.5),
                tdc_a: Some(42.1),
                edc_a: Some(71.0),
                soc_power_w: Some(11.2),
                peak_freq_mhz: Some(5450),
            }),
            cpu_cores: vec![CpuCore {
                id: 3,
                freq_mhz: Some(5425),
                eff_freq_mhz: Some(4120),
                temp_c: Some(51.8),
                load_pct: Some(42.4),
                voltage_mv: Some(1245),
                power_mw: Some(4820),
            }],
            sensors: vec![
                SensorReading {
                    id: "nvme0:composite".into(),
                    chip: "nvme".into(),
                    label: "nvme0 Composite".into(),
                    kind: SensorKind::StorageTemp,
                    value: 41.3,
                },
                SensorReading {
                    id: "nct6799:fan1".into(),
                    chip: "nct6799".into(),
                    label: "CPU Fan".into(),
                    kind: SensorKind::FanRpm,
                    value: 1120.0,
                },
                SensorReading {
                    id: "nct6799:temp1".into(),
                    chip: "nct6799".into(),
                    label: "Motherboard (SYSTIN)".into(),
                    kind: SensorKind::Temperature,
                    value: 34.5,
                },
                SensorReading {
                    id: "zensmu:vddcr_soc".into(),
                    chip: "zensmu".into(),
                    label: "VDDCR SoC".into(),
                    kind: SensorKind::VoltageMv,
                    value: 1247.0,
                },
                SensorReading {
                    id: "amdgpu:power1".into(),
                    chip: "amdgpu".into(),
                    label: "PPT".into(),
                    kind: SensorKind::PowerW,
                    value: 22.5,
                },
            ],
        };

        let snap = CounterSnapshot::from_frame(&frame);
        assert_eq!(snap.cpu_package.load_pct, 19);
        assert_eq!(snap.cpu_package.temp_deci_c, 542);
        assert_eq!(snap.cpu_package.power_mw, 68_500);
        assert_eq!(snap.cpu_package.tdc_ma, 42_100);
        assert_eq!(snap.cpu_package.edc_ma, 71_000);
        assert_eq!(snap.cpu_package.soc_power_mw, 11_200);
        assert_eq!(snap.cpu_package.peak_freq_mhz, 5450);

        assert_eq!(snap.cpu_cores.len(), 1);
        assert_eq!(snap.cpu_cores[0].instance_name, "Core 03");
        assert_eq!(snap.cpu_cores[0].temp_deci_c, 518);
        assert_eq!(snap.cpu_cores[0].load_pct, 42);

        assert_eq!(snap.storage.len(), 1);
        assert_eq!(snap.storage[0].temp_deci_c, 413);

        assert_eq!(snap.fans.len(), 1);
        assert_eq!(snap.fans[0].speed_rpm, 1120);

        assert_eq!(snap.sensors.len(), 3);
        assert_eq!(snap.sensors[0].instance_name, "Motherboard _SYSTIN_");
        assert_eq!(snap.sensors[0].temp_deci_c, 345);
        assert_eq!(snap.sensors[1].voltage_mv, 1247);
        assert_eq!(snap.sensors[2].power_mw, 22_500);
    }

    #[test]
    fn clamps_negative_and_nan_values_to_zero() {
        assert_eq!(scale_f64_to_u32(-60.0, 10.0), 0);
        assert_eq!(scale_f64_to_u32(f64::NAN, 10.0), 0);
        assert_eq!(scale_f64_to_u32(f64::INFINITY, 10.0), 0);
    }

    #[test]
    fn staleness_tracker_transitions_once_per_timeout() {
        let start = Instant::now();
        let mut tracker = StalenessTracker::new(Duration::from_secs(5));
        assert!(tracker.is_stale());
        assert!(!tracker.check_transition_to_stale(start));

        tracker.mark_fresh(start);
        assert!(!tracker.is_stale());
        assert!(!tracker.check_transition_to_stale(start + Duration::from_secs(4)));
        assert!(tracker.check_transition_to_stale(start + Duration::from_secs(5)));
        assert!(tracker.is_stale());
        // Does not fire again until a fresh frame arrives.
        assert!(!tracker.check_transition_to_stale(start + Duration::from_secs(10)));
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let max = Duration::from_millis(5000);
        assert_eq!(
            next_backoff(Duration::from_millis(500), max),
            Duration::from_millis(1000)
        );
        assert_eq!(
            next_backoff(Duration::from_millis(4000), max),
            Duration::from_millis(5000)
        );
    }
}
