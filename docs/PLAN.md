# Implementation Plan: `vmsensors`

A standalone Rust project that streams Linux hypervisor hardware telemetry (AMD Ryzen per-core clocks/temps/voltages/power via `zensmu`, per-core load via `/proc/stat`, and NVMe/fan/motherboard sensors via `/sys/class/hwmon`) to Windows 11 KVM guests over **virtio-serial**, exposing them as native **Windows Performance Counters (Perflib v2)** and optionally **HWiNFO64 Custom Sensors**.

Once `vmsensors` publishes its first release, host automation (e.g. Ansible roles) can consume pinned release artifacts cleanly.

---

## 1. Architecture Overview

```mermaid
flowchart LR
    subgraph Host["Linux Hypervisor (housekeeping cores)"]
        Z["zensmu telemetry --json"]
        H["/sys/class/hwmon/*"]
        P["/proc/stat & cpufreq"]
        HD["vmsensors-host (systemd)"]
        SOCK["/run/vmsensors/*.sock (QEMU bind)"]
        Z --> HD
        H --> HD
        P --> HD
        HD -->|"NDJSON frames (500-1000ms)"| SOCK
    end

    subgraph Guest["Windows 11 VM"]
        VS["virtio-serial (\\\\.\\Global\\org.vmsensors.v1)"]
        WS["vmsensors-win (Windows Service)"]
        PL["Perflib v2 Provider (PerfMon / PDH / RTSS)"]
        HW["HWiNFO64 Custom Sensors (optional)"]
        SOCK -.->|"virtio-serial"| VS
        VS --> WS
        WS --> PL
        WS -.-> HW
    end
```

### Key Design Decisions
- **QEMU binds the Unix socket (`mode="bind"`), `vmsensors-host` connects**: QEMU creates `/run/vmsensors/<vm>.sock` on VM start and removes it on stop. `vmsensors-host` watches `/run/vmsensors/` and connects automatically. This ensures VMs never fail to boot if the host daemon is restarting, and VMs can reboot freely without restarting `vmsensors-host`.
- **NDJSON framing (`org.vmsensors.v1`)**: Newline-delimited JSON frames over the byte stream. Easy to inspect with `socat` on Linux, trivial to resynchronize after a VM reboot or reconnect (discard any partial line up to `\n`), and negligible CPU/bandwidth at 1–2 Hz (~2–4 KB/frame).
- **Perflib v2 (not legacy v1)**: Uses `PerfStartProvider` / `PerfCreateInstance` / `PerfSetULongCounterValue` from `advapi32.dll` (via the official `windows` crate). Values are pushed into memory on each frame so `perfmon.exe`, `Get-Counter`, and RTSS `PerfCounter.dll` read instantaneously with zero callback overhead.
- **Branching discipline**: All implementation work happens on `feature/*` branches (never pushing directly to `main`).

---

## 2. Repository & Cargo Workspace Layout

```text
vmsensors/
├── Cargo.toml                  # Workspace: protocol, host, guest-win
├── README.md
├── docs/
│   └── PLAN.md                 # Copy of this plan
├── crates/
│   ├── protocol/               # Shared serde types, framing, schema v1
│   │   └── src/
│   │       ├── lib.rs
│   │       └── frame.rs
│   ├── host/                   # Binary: vmsensors-host (Linux)
│   │   └── src/
│   │       ├── main.rs
│   │       ├── config.rs       # /etc/vmsensors/host.toml
│   │       ├── collectors/
│   │       │   ├── mod.rs      # Pluggable Collector trait
│   │       │   ├── proc_stat.rs
│   │       │   ├── cpufreq.rs
│   │       │   ├── hwmon.rs
│   │       │   └── zensmu.rs
│   │       └── transport.rs    # Directory watcher + per-VM Unix socket client
│   └── guest-win/              # Binary: vmsensors-win (Windows 11)
│       ├── build.rs            # Runs ctrpp.exe + compiles .rc into binary
│       └── src/
│           ├── main.rs         # --console mode + Windows Service entry
│           ├── config.rs       # %ProgramData%\vmsensors\guest.toml
│           ├── serial.rs       # \\.\Global\org.vmsensors.v1 reader + reconnect
│           ├── perflib.rs      # Perflib v2 provider + dynamic instances
│           └── hwinfo.rs       # Optional HWiNFO64 Custom Sensors registry writer
├── manifest/
│   └── vmsensors.man           # Perflib v2 XML instrumentation manifest
├── packaging/
│   ├── linux/
│   │   ├── vmsensors-host.service
│   │   └── host.example.toml
│   └── windows/
│       ├── install.ps1         # lodctr /m + sc.exe create + start
│       ├── uninstall.ps1       # stop + sc.exe delete + unlodctr /m
│       └── guest.example.toml
└── .github/
    └── workflows/
        ├── ci.yml              # Linux + Windows build, clippy, test
        └── release.yml         # Tagged releases: Linux tarball/.deb + Windows zip
```

---

## 3. Wire Protocol (`crates/protocol`)

Each message is a single UTF-8 JSON line terminated by `\n`:

```json
{
  "v": 1,
  "ts_ms": 1733960000000,
  "cpu_package": {
    "load_pct": 18.4,
    "temp_c": 54.2,
    "power_w": 68.5,
    "ppt_w": 68.5,
    "tdc_a": 42.1,
    "edc_a": 71.0,
    "soc_power_w": 11.2,
    "peak_freq_mhz": 5450
  },
  "cpu_cores": [
    {
      "id": 0,
      "freq_mhz": 5425,
      "eff_freq_mhz": 4120,
      "temp_c": 51.8,
      "load_pct": 42.0,
      "voltage_mv": 1245,
      "power_mw": 4820
    }
  ],
  "sensors": [
    { "id": "nvme0:composite", "chip": "nvme", "label": "nvme0 Composite", "kind": "storage_temp", "value": 41.0 },
    { "id": "nct6775:fan1",    "chip": "nct6775", "label": "CPU Fan",       "kind": "fan_rpm",      "value": 1120.0 },
    { "id": "nct6775:temp2",   "chip": "nct6775", "label": "Motherboard",   "kind": "temperature",  "value": 34.5 },
    { "id": "nct6775:in0",     "chip": "nct6775", "label": "Vcore",         "kind": "voltage_mv",   "value": 1240.0 }
  ]
}
```

- All optional fields use `Option<T>` so collectors can degrade gracefully (e.g. hosts without `zensmu` still populate `load_pct` and `freq_mhz`).
- `id` is a stable key for Perflib instance tracking; `label` is the display name shown in PerfMon / HWiNFO64.

---

## 4. Linux Host Daemon (`crates/host`)

### Pluggable `Collector` Trait
```rust
pub trait Collector: Send {
    fn name(&self) -> &'static str;
    fn collect(&mut self, frame: &mut TelemetryFrame) -> anyhow::Result<()>;
}
```

1. **`ProcStatCollector`**: Reads `/proc/stat`, computes per-core and total utilization percentages from idle/total jiffy deltas.
2. **`CpuFreqCollector`**: Reads `/sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq` (kHz → MHz) as a baseline.
3. **`HwmonCollector`**:
   - Scans `/sys/class/hwmon/hwmon*` (re-scanning periodically only if hwmon list changes, keeping file descriptors/paths cached).
   - Reads `name`, `*_label`, and `*_input` for `temp*` (m°C → °C), `fan*` (RPM), `in*` (mV), `power*` (µW → W).
   - Classifies `nvme` / `drivetemp` chips as `storage_temp` so they appear in the dedicated `Host Storage` counter set.
   - Supports `host.toml` allow/deny glob filters and custom friendly labels (e.g. `nct6775:fan1 = "AIO Pump"`).
4. **`ZensmuCollector`** (optional, auto-enabled if `zensmu` is found or configured):
   - Runs `zensmu telemetry --json` with a short timeout (e.g. 500 ms).
   - Populates `cpu_package` (Tctl/Tdie, PPT/TDC/EDC, package/SoC power) and enriches `cpu_cores` (actual & effective freq, per-core temp, voltage, power).
   - **Pre-implementation check**: Capture one real `zensmu telemetry --json` output from a Ryzen Linux host to lock down exact field names and add it as a unit test fixture.

### Systemd & Isolation
- `vmsensors-host.service` runs under a dedicated unprivileged user (in `dialout`/socket group or with `RuntimeDirectory=vmsensors` + `RuntimeDirectoryMode=0770` shared with `libvirt-qemu`).
- Supports `CPUAffinity=` (configured by Ansible from `cpu_housekeeping`) so polling never touches isolated VM cores.

---

## 5. Windows 11 Guest Service (`crates/guest-win`)

### Virtio-Serial Reader (`serial.rs`)
- Opens `\\.\Global\org.vmsensors.v1` via `CreateFileW` (requiring the standard `virtio-win` `vioserial` driver).
- Reads lines into a bounded buffer, deserializes `TelemetryFrame`, and publishes to the exporters.
- On disconnect/error (e.g. host daemon restart), backs off (500 ms → 5 s) and reconnects cleanly.
- If no valid frame arrives within a configurable staleness window (default 5 s), clears/zeros active counter values so monitoring tools don't display frozen temperatures.

### Perflib v2 Provider (`perflib.rs` + `manifest/vmsensors.man`)
Counter Sets defined in `vmsensors.man`:

| Counter Set | Instances | Counters (raw integer + `defaultScale`) |
|---|---|---|
| **Host CPU Package** | Single | Load (%), Temp (0.1 °C), Power (mW), PPT (mW), TDC (mA), EDC (mA), SoC Power (mW), Peak Freq (MHz) |
| **Host CPU Core** | Multiple (`Core 00`..`Core N`) | Freq (MHz), Effective Freq (MHz), Temp (0.1 °C), Load (%), Voltage (mV), Power (mW) |
| **Host Storage** | Multiple (`nvme0 Composite`, ...) | Temp (0.1 °C) |
| **Host Fans** | Multiple (`CPU Fan`, ...) | Speed (RPM) |
| **Host Sensors** | Multiple (`Motherboard`, `Vcore`, ...) | Temp (0.1 °C), Voltage (mV), Power (mW) |

- `build.rs` locates `ctrpp.exe` from the Windows SDK, generates the counter header/resource file, and compiles the `.rc` resource into `vmsensors-win.exe`.
- `install.ps1` copies files to `C:\Program Files\vmsensors\`, runs `lodctr /m:vmsensors.man`, registers the Windows Service, and starts it.

### Optional HWiNFO64 Custom Sensors Export (`hwinfo.rs`)
- Controlled by `hwinfo_export = true` in `guest.toml`.
- Writes native floating-point values and units to HWiNFO64's Custom Sensors registry layout (`Sensors\Custom\<Group>\<Type><Index>` with `Name` and `Value`).
- **Session/HKCU note**: Because a Windows Service runs as `LocalSystem` while HWiNFO64 reads `HKCU\Software\HWiNFO64\Sensors\Custom` of the interactive user, `hwinfo.rs` will enumerate the active console user's SID via `WTSGetActiveConsoleSessionId` + `WTSQueryUserToken` and write under `HKEY_USERS\<SID>\Software\HWiNFO64\Sensors\Custom` (skipping gracefully when no user is logged in).

---

## 6. Phased Execution Plan

1. **Phase 1 — Workspace & Protocol (`feature/workspace-protocol`)**
   - Initialize git repo, Cargo workspace, `crates/protocol` with serialization/framing unit tests.
2. **Phase 2 — Linux Host Daemon (`feature/host-daemon`)**
   - Implement `ProcStatCollector`, `CpuFreqCollector`, `HwmonCollector`, `ZensmuCollector` (using a captured JSON fixture from a Ryzen host), `host.toml` config, and Unix socket directory watcher/broadcaster.
   - Add mock sysfs & mock Unix socket integration tests.
3. **Phase 3 — Windows Guest Service & Perflib v2 (`feature/windows-guest`)**
   - Author `manifest/vmsensors.man`, `build.rs` (`ctrpp.exe` integration), `serial.rs`, `perflib.rs`, `--console` debug mode, and Windows Service wrapper.
   - Add `install.ps1` / `uninstall.ps1`.
4. **Phase 4 — HWiNFO64 Exporter (`feature/hwinfo-export`)**
   - Implement active-user SID resolution and `HKEY_USERS\<SID>\Software\HWiNFO64\Sensors\Custom` writer.
5. **Phase 5 — CI/CD & Packaging (`feature/ci-packaging`)**
   - GitHub Actions workflows for Linux + Windows builds and tagged releases.
   - Packaging & deployment documentation (systemd unit pinned to housekeeping cores, `<channel type="unix">` libvirt snippet).

---

## 7. Verification Plan

- **Unit & Integration Tests (`cargo test`)**:
  - Protocol round-trip & malformed-line resync tests.
  - Host collector tests against synthetic `/proc/stat`, `/sys/class/hwmon`, and real `zensmu telemetry --json` fixtures.
  - Unix socket reconnect/multi-VM fan-out tests.
- **Host Live Test (on Linux KVM host)**:
  - Run `vmsensors-host --once` to inspect the JSON snapshot.
  - Connect with `socat` to verify NDJSON streaming on a test socket.
- **Windows 11 VM Live Test**:
  - Verify `\\.\Global\org.vmsensors.v1` opens with `vmsensors-win --console`.
  - Run `install.ps1`, then verify in PowerShell:
    - `Get-Counter '\Host CPU Core(*)\Frequency (MHz)'`
    - `Get-Counter '\Host CPU Core(*)\Temperature (0.1 C)'`
    - `Get-Counter '\Host Storage(*)\Temperature (0.1 C)'`
    - `Get-Counter '\Host Fans(*)\Speed (RPM)'`
  - Open `perfmon.exe` and verify live graphs + RTSS `PerfCounter.dll` / HWiNFO64 Custom Sensors.
  - Reboot the Windows VM and restart `vmsensors-host` independently to confirm clean automatic reconnection.
