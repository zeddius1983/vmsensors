# Known & Anticipated Pitfalls

## 1. Windows Service Session 0 vs. HWiNFO64 `HKCU` & Registry Units
- **Pitfall**: Writing to `HKCU\Software\HWiNFO64\Sensors\Custom` from a Windows Service running as `LocalSystem` writes to `HKEY_USERS\.DEFAULT`, which HWiNFO64 running under the interactive user will never see.
- **Mitigation**: Resolve the active console session's user SID (`WTSGetActiveConsoleSessionId` + `WTSQueryUserToken` + `GetTokenInformation(TokenUser)` + `ConvertSidToStringSidW`) and write under `HKEY_USERS\<SID>\Software\HWiNFO64\Sensors\Custom`. Gracefully skip writes when no interactive user is logged in, and fall back to `HKCU` in `--console` mode.
- **Units & Staleness**: HWiNFO64 `Volt*` keys expect **Volts** (`V`, e.g., `"1.245"`), `Power*` expects **Watts** (`W`), `Temp*` expects **°C** with dot-decimal formatting (`"47.4"`). On staleness timeout, zero `Value` to `"0"` rather than deleting keys so live HWiNFO64 layouts update immediately without requiring a sensor reset.

## 2. Frozen Telemetry After Host Disconnect
- **Pitfall**: If `vmsensors-host` stops or the virtio-serial stream stalls, Perflib v2 retains the last pushed counter values indefinitely, causing monitoring overlays (RTSS/PerfMon) to show stale temperatures.
- **Mitigation**: `vmsensors-win` must enforce a staleness timeout (default 5 s) and zero/clear active counters when no valid frame arrives within the window.

## 3. Partial / Corrupt Frames on Reconnect or VM Reboot
- **Pitfall**: Virtio-serial is a raw byte stream; reconnecting mid-frame can deliver a truncated JSON fragment before the next newline.
- **Mitigation**: `protocol::FrameDecoder` discards malformed lines and resumes cleanly on the next `\n`, while enforcing `MAX_FRAME_BYTES` to guard against unbounded buffer growth if `\n` is missing.

## 4. `zensmu telemetry --json` Schema Verification
- **Pitfall**: Field names and units in `zensmu telemetry --json` must not be guessed.
- **Finding (verified on AMD Granite Ridge with `brauliobo/zensmu`)**:
  - `zensmu telemetry --json` emits `TelemetrySnapshot` with `_value_` / `_limit_` suffixes: `tctl_value_c`, `ppt_value_w`, `tdc_value_a`, `edc_value_a`, `ccd_temps_c` (`{"1": 35.5, "2": 34.0}`), `fclk_mhz`, `uclk_mhz`, `mclk_mhz`, `vddcr_soc_v`, etc.
  - Per-core metrics (`CoreMetricsSample`) are **not** included in `zensmu telemetry --json` by default; `ZensmuCollector` maps package + CCD temps + `vddcr_soc_v` today and optionally parses a `cores` array if present in future `zensmu` versions.
  - A real capture fixture is checked in at `crates/host/tests/fixtures/zensmu_telemetry.json`.

## 5. Perflib v2 Integer Scaling & `ctrpp.exe`
- **Pitfall**: Perflib v2 raw counters are integers (`u32`/`u64`), not floats. Fractional values (e.g., °C to 0.1 °C, watts to mW) must be scaled consistently with `defaultScale` in `manifest/vmsensors.man`.
- **Mitigation**: Document exact scaling factors in both `manifest/vmsensors.man` and `crates/guest-win/src/perflib.rs`, and keep `build.rs` locating `ctrpp.exe` cleanly from the Windows SDK.

## 6. Host CPU Isolation (`CPUAffinity`), IPIs, & Slow Sensor Buses
- **Pitfall 1 (`amd-pstate-epp` IPIs to isolated VM cores)**: On Linux hosts using `amd-pstate-epp` / `acpi-cpufreq` with `nohz_full` VM cores, reading `/sys/devices/system/cpu/cpu<N>/cpufreq/scaling_cur_freq` issues an IPI (`smp_call_function_single`) to core `<N>` to read `APERF`/`MPERF`.
  - **Mitigation**: `CpuFreqCollector` defaults to `skip_isolated = true`, reading `/sys/devices/system/cpu/nohz_full` and `isolated` to skip polling isolated VM cores.
- **Pitfall 2 (Multi-thread Tokio worker pool)**: Default `#[tokio::main]` spawns one worker thread per logical CPU (32 threads on a 16C/32T Ryzen).
  - **Mitigation**: `vmsensors-host` uses `#[tokio::main(flavor = "current_thread")]` (1 thread total), skips all polling when 0 VMs are connected, and runs with `Nice=19`, `IOSchedulingClass=idle`, `CPUSchedulingPolicy=batch`, and `CPUAffinity=` (housekeeping cores) in systemd.
- **Pitfall 3 (Slow ACPI EC & unused SuperIO channels)**: Polling `asusec` (ASUS ACPI EC) holds the global ACPI EC lock and adds tens of milliseconds of kernel I/O per tick; polling dozens of unused `nct6799` registers wastes LPC bus cycles.
  - **Mitigation**: Recommend `deny = ["asusec:*"]` or an explicit `hwmon.allow` list in `host.toml`, and cache `/sys/class/hwmon` paths rather than rescanning every tick.
- **Pitfall 4 (Systemd `RuntimeDirectory=` deleting live QEMU sockets)**: Without `RuntimeDirectoryPreserve=yes`, stopping or restarting `vmsensors-host.service` causes systemd to delete `/run/vmsensors/*`, removing active QEMU-bound VM sockets.
  - **Mitigation**: Always set `RuntimeDirectoryPreserve=yes` in `vmsensors-host.service`.
