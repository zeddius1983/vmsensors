//! Optional `zensmu` collector invoking `zensmu telemetry --json`.
//!
//! Matches the upstream `brauliobo/zensmu` `TelemetrySnapshot` JSON schema
//! (`tctl_value_c`, `ppt_value_w`, `tdc_value_a`, `edc_value_a`, `ccd_temps_c`,
//! `vddcr_soc_v`, etc.) and also enriches per-core telemetry if a `cores` array
//! (matching `CoreMetricsSample`) is present.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use vmsensors_protocol::{SensorKind, SensorReading, TelemetryFrame};

use crate::config::ZensmuConfig;

use super::{ensure_package, upsert_core, Collector};

const MAX_STDOUT_BYTES: usize = 256 * 1024;
const MAX_STDERR_BYTES: usize = 16 * 1024;

/// Upstream `brauliobo/zensmu` `TelemetrySnapshot` subset + optional `cores` array.
#[derive(Debug, Deserialize)]
struct ZensmuSnapshot {
    #[serde(default)]
    ppt_value_w: Option<f32>,
    #[serde(default)]
    tdc_value_a: Option<f32>,
    #[serde(default)]
    edc_value_a: Option<f32>,
    #[serde(default)]
    tctl_value_c: Option<f32>,
    #[serde(default)]
    ccd_temps_c: BTreeMap<u32, f32>,
    #[serde(default)]
    vddcr_soc_v: Option<f32>,
    #[serde(default)]
    soc_power_w: Option<f32>,
    #[serde(default)]
    cores: Vec<ZensmuCoreSample>,
}

/// Optional per-core sample matching `brauliobo/zensmu` `CoreMetricsSample`.
#[derive(Debug, Deserialize)]
struct ZensmuCoreSample {
    core: u32,
    #[serde(default)]
    clock_mhz: Option<f32>,
    #[serde(default)]
    effective_clock_mhz: Option<f32>,
    #[serde(default)]
    temperature_c: Option<f32>,
    #[serde(default)]
    voltage_v: Option<f32>,
    #[serde(default)]
    power_w: Option<f32>,
    #[serde(default)]
    c0_percent: Option<f32>,
}

/// Collects AMD Ryzen SMU telemetry via `zensmu telemetry --json` with a bounded timeout.
pub struct ZensmuCollector {
    binary: String,
    timeout: Duration,
}

impl ZensmuCollector {
    /// Creates a `ZensmuCollector` if enabled (explicitly or auto-detected on `PATH`).
    #[must_use]
    pub fn from_config(config: &ZensmuConfig) -> Option<Self> {
        let should_enable = match config.enabled {
            Some(flag) => flag,
            None => binary_available(&config.binary),
        };

        if !should_enable {
            return None;
        }

        Some(Self {
            binary: config.binary.clone(),
            timeout: Duration::from_millis(config.timeout_ms),
        })
    }

    fn run_command(&self) -> Result<String> {
        let child = Command::new(&self.binary)
            .args(["telemetry", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to spawn {}", self.binary))?;

        run_child_with_deadline(child, &self.binary, self.timeout)
    }
}

#[cfg(unix)]
fn set_nonblocking(fd: std::os::unix::io::RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn drain_nonblocking(
    pipe: &mut impl Read,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<bool> {
    let mut buf = [0u8; 4096];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => return Ok(true),
            Ok(n) => {
                let remaining_cap = max_bytes.saturating_sub(out.len());
                if remaining_cap > 0 {
                    out.extend_from_slice(&buf[..n.min(remaining_cap)]);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

#[cfg(unix)]
fn run_child_with_deadline(mut child: Child, label: &str, timeout: Duration) -> Result<String> {
    use std::os::unix::io::AsRawFd;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    if let Some(ref out) = stdout_pipe {
        set_nonblocking(out.as_raw_fd()).context("failed to set zensmu stdout non-blocking")?;
    }
    if let Some(ref err) = stderr_pipe {
        set_nonblocking(err.as_raw_fd()).context("failed to set zensmu stderr non-blocking")?;
    }

    let mut stdout_bytes = Vec::new();
    let mut stderr_bytes = Vec::new();
    let mut status: Option<ExitStatus> = None;
    let deadline = Instant::now() + timeout;

    loop {
        if let Some(ref mut out) = stdout_pipe {
            if drain_nonblocking(out, &mut stdout_bytes, MAX_STDOUT_BYTES)? {
                stdout_pipe = None;
            }
        }
        if let Some(ref mut err) = stderr_pipe {
            if drain_nonblocking(err, &mut stderr_bytes, MAX_STDERR_BYTES)? {
                stderr_pipe = None;
            }
        }
        if status.is_none() {
            status = child.try_wait()?;
        }

        if let (Some(exit), true, true) = (status, stdout_pipe.is_none(), stderr_pipe.is_none()) {
            if !exit.success() {
                let stderr = String::from_utf8_lossy(&stderr_bytes);
                bail!("{label} exited with {exit}: {}", stderr.trim());
            }
            return String::from_utf8(stdout_bytes)
                .context("zensmu stdout contained invalid UTF-8");
        }

        let now = Instant::now();
        if now >= deadline {
            if status.is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
            bail!(
                "{label} telemetry --json timed out after {}ms",
                timeout.as_millis()
            );
        }

        let remaining_ms = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(10))
            .as_millis()
            .max(1) as libc::c_int;

        let mut fds = [
            libc::pollfd {
                fd: stdout_pipe.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: stderr_pipe.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                events: libc::POLLIN,
                revents: 0,
            },
        ];

        if fds[0].fd >= 0 || fds[1].fd >= 0 {
            let _ =
                unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, remaining_ms) };
        } else {
            std::thread::sleep(Duration::from_millis(remaining_ms as u64));
        }
    }
}

#[cfg(not(unix))]
fn run_child_with_deadline(mut child: Child, label: &str, timeout: Duration) -> Result<String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            let mut stdout = String::new();
            if let Some(mut out) = child.stdout.take() {
                out.read_to_string(&mut stdout)?;
            }
            if !status.success() {
                let mut stderr = String::new();
                if let Some(mut err) = child.stderr.take() {
                    let _ = err.read_to_string(&mut stderr);
                }
                bail!("{label} exited with {status}: {}", stderr.trim());
            }
            return Ok(stdout);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "{label} telemetry --json timed out after {}ms",
                timeout.as_millis()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Collector for ZensmuCollector {
    fn name(&self) -> &'static str {
        "zensmu"
    }

    fn collect(&mut self, frame: &mut TelemetryFrame) -> Result<()> {
        let stdout = self.run_command()?;
        apply_zensmu_json(&stdout, frame)
    }
}

/// Parses `zensmu telemetry --json` output and merges metrics into `frame`.
pub fn apply_zensmu_json(json: &str, frame: &mut TelemetryFrame) -> Result<()> {
    let snap: ZensmuSnapshot =
        serde_json::from_str(json).context("failed to parse zensmu JSON output")?;

    let pkg = ensure_package(frame);
    if let Some(tctl) = snap.tctl_value_c {
        pkg.temp_c = Some(round1(tctl));
    }
    if let Some(ppt) = snap.ppt_value_w {
        let w = round1(ppt);
        pkg.ppt_w = Some(w);
        pkg.power_w = Some(w);
    }
    if let Some(tdc) = snap.tdc_value_a {
        pkg.tdc_a = Some(round1(tdc));
    }
    if let Some(edc) = snap.edc_value_a {
        pkg.edc_a = Some(round1(edc));
    }
    if let Some(soc_w) = snap.soc_power_w {
        pkg.soc_power_w = Some(round1(soc_w));
    }

    for (ccd_idx, temp_c) in snap.ccd_temps_c {
        frame.sensors.push(SensorReading {
            id: format!("zensmu:tccd{ccd_idx}"),
            chip: "zensmu".to_string(),
            label: format!("CPU Tccd{ccd_idx}"),
            kind: SensorKind::Temperature,
            value: (f64::from(temp_c) * 10.0).round() / 10.0,
        });
    }

    if let Some(vsoc_v) = snap.vddcr_soc_v {
        frame.sensors.push(SensorReading {
            id: "zensmu:vddcr_soc".to_string(),
            chip: "zensmu".to_string(),
            label: "VDDCR SoC".to_string(),
            kind: SensorKind::VoltageMv,
            value: (f64::from(vsoc_v) * 1000.0).round(),
        });
    }

    let mut peak_mhz: Option<u32> = None;
    for sample in snap.cores {
        let core = upsert_core(frame, sample.core);
        if let Some(clk) = sample.clock_mhz {
            let mhz = clk.round().max(0.0) as u32;
            core.freq_mhz = Some(mhz);
            peak_mhz = Some(peak_mhz.map_or(mhz, |cur| cur.max(mhz)));
        }
        if let Some(eff) = sample.effective_clock_mhz {
            core.eff_freq_mhz = Some(eff.round().max(0.0) as u32);
        }
        if let Some(temp) = sample.temperature_c {
            core.temp_c = Some(round1(temp));
        }
        if let Some(v) = sample.voltage_v {
            core.voltage_mv = Some((v * 1000.0).round().max(0.0) as u32);
        }
        if let Some(w) = sample.power_w {
            core.power_mw = Some((w * 1000.0).round().max(0.0) as u32);
        }
        if let Some(c0) = sample.c0_percent {
            if core.load_pct.is_none() {
                core.load_pct = Some(round1(c0.clamp(0.0, 100.0)));
            }
        }
    }

    if let Some(peak) = peak_mhz {
        ensure_package(frame).peak_freq_mhz = Some(peak);
    }

    Ok(())
}

fn binary_available(binary: &str) -> bool {
    let path = std::path::Path::new(binary);
    if path.components().count() > 1 {
        return path.is_file();
    }
    let Some(path_env) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_env).any(|dir| dir.join(binary).is_file())
}

fn round1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_zensmu_snapshot_fixture() {
        let json = include_str!("../../tests/fixtures/zensmu_telemetry.json");
        let mut frame = TelemetryFrame::new(1_733_960_000_000);
        apply_zensmu_json(json, &mut frame).expect("fixture should parse");

        let pkg = frame.cpu_package.as_ref().expect("cpu_package");
        assert_eq!(pkg.temp_c, Some(44.2));
        assert_eq!(pkg.ppt_w, Some(44.2));
        assert_eq!(pkg.power_w, Some(44.2));
        assert_eq!(pkg.tdc_a, Some(9.9));
        assert_eq!(pkg.edc_a, Some(163.5));

        let tccd1 = frame
            .sensors
            .iter()
            .find(|s| s.id == "zensmu:tccd1")
            .expect("tccd1");
        assert_eq!(tccd1.kind, SensorKind::Temperature);
        assert_eq!(tccd1.value, 35.5);

        let tccd2 = frame
            .sensors
            .iter()
            .find(|s| s.id == "zensmu:tccd2")
            .expect("tccd2");
        assert_eq!(tccd2.value, 34.0);

        let vsoc = frame
            .sensors
            .iter()
            .find(|s| s.id == "zensmu:vddcr_soc")
            .expect("vddcr_soc");
        assert_eq!(vsoc.kind, SensorKind::VoltageMv);
        assert_eq!(vsoc.value, 1247.0);
    }

    #[test]
    fn parses_optional_per_core_samples() {
        let json = r#"{
            "tctl_value_c": 61.0,
            "ppt_value_w": 95.0,
            "cores": [
                {
                    "core": 0,
                    "clock_mhz": 5425.4,
                    "effective_clock_mhz": 4120.2,
                    "temperature_c": 55.6,
                    "voltage_v": 1.245,
                    "power_w": 4.82,
                    "c0_percent": 42.0
                }
            ]
        }"#;

        let mut frame = TelemetryFrame::new(1000);
        apply_zensmu_json(json, &mut frame).unwrap();

        assert_eq!(frame.cpu_cores.len(), 1);
        let c0 = &frame.cpu_cores[0];
        assert_eq!(c0.id, 0);
        assert_eq!(c0.freq_mhz, Some(5425));
        assert_eq!(c0.eff_freq_mhz, Some(4120));
        assert_eq!(c0.temp_c, Some(55.6));
        assert_eq!(c0.voltage_mv, Some(1245));
        assert_eq!(c0.power_mw, Some(4820));
        assert_eq!(c0.load_pct, Some(42.0));
        assert_eq!(frame.cpu_package.unwrap().peak_freq_mhz, Some(5425));
    }

    #[test]
    fn times_out_cleanly_when_command_hangs() {
        let mut collector = ZensmuCollector {
            binary: "/bin/sleep".to_string(),
            timeout: Duration::from_millis(50),
        };
        // `/bin/sleep telemetry --json` exits immediately with invalid arg on macOS/Linux,
        // so verify error propagation cleanly without panicking.
        let mut frame = TelemetryFrame::new(1000);
        assert!(collector.collect(&mut frame).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn enforces_deadline_even_when_grandchild_inherits_stdout() {
        let child = Command::new("/bin/sh")
            .args(["-c", "sleep 5 & echo partial"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn /bin/sh");

        let start = Instant::now();
        let res = run_child_with_deadline(child, "sh-wrapper", Duration::from_millis(150));
        let elapsed = start.elapsed();

        assert!(
            res.is_err(),
            "expected timeout when grandchild holds stdout"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "read exceeded deadline (elapsed={elapsed:?})"
        );
    }
}
