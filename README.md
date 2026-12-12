# vmsensors

**Stream Linux KVM hypervisor hardware telemetry into Windows 11 guests as native Windows Performance Counters (and optional HWiNFO64 Custom Sensors).**

`vmsensors` lets you monitor real host CPU temperatures, per-core frequencies, power/voltages, NVMe temperatures, and chassis/CPU fan speeds directly inside your Windows 11 VM—using standard tools like `perfmon.exe`, PowerShell `Get-Counter`, RTSS (`PerfCounter.dll`), and HWiNFO64—over a low-overhead `virtio-serial` channel with no network exposure required.

> **Status**: Active development (Phase 1 Protocol, Phase 2 Linux Host Daemon, Phase 3 Windows 11 Perflib v2 Service, and Phase 4 HWiNFO64 Custom Sensors Exporter complete; Phase 5 Release Packaging next). See [`docs/PLAN.md`](docs/PLAN.md) for the full roadmap.

---

## Features

- **AMD Ryzen deep telemetry**: Per-core actual & effective clocks, temperatures, voltages, power, and package metrics (Tctl/Tdie, PPT/TDC/EDC, SoC power) via [`zensmu`](https://github.com/d0u9/ryzen_smu) / `zensmu telemetry --json` (optional; degrades gracefully when unavailable).
- **Standard Linux sensors**: Per-core CPU utilization (`/proc/stat`), CPU frequencies (`cpufreq`), and NVMe / fan / motherboard temperature, voltage, and power sensors (`/sys/class/hwmon`).
- **Zero-network transport**: Streams lightweight newline-delimited JSON (NDJSON) over `virtio-serial` (`org.vmsensors.v1`). VMs boot independently of the host daemon and reconnect automatically across reboots or daemon restarts.
- **Native Windows Performance Counters (Perflib v2)**: Exposes `Host CPU Package`, `Host CPU Core`, `Host Storage`, `Host Fans`, and `Host Sensors` counter sets with zero callback overhead for `perfmon.exe`, PowerShell, and RTSS overlays.
- **Optional HWiNFO64 Custom Sensors**: Opt-in registry exporter for native floating-point sensors inside HWiNFO64.
- **VFIO-friendly**: Designed to run on Linux housekeeping cores (`CPUAffinity=`) without touching isolated VM CPU cores.

---

## How It Works

```text
Linux Host (vmsensors-host)                 Windows 11 Guest (vmsensors-win)
  zensmu / hwmon / proc_stat                  \\.\Global\org.vmsensors.v1
             │                                             │
             └──► /run/vmsensors/<vm>.sock ══virtio-serial══┴──► Perflib v2 (PerfMon / RTSS)
                                                           └──► HWiNFO64 Custom Sensors (optional)
```

---

## Quickstart (Planned MVP Workflow)

### 1. Configure libvirt VM channel
Add a `virtio-serial` Unix socket channel to your Windows 11 VM XML (QEMU binds the socket):

```xml
<channel type="unix">
  <source mode="bind" path="/run/vmsensors/win11.sock"/>
  <target type="virtio" name="org.vmsensors.v1"/>
</channel>
```

### 2. Run the Linux host daemon
Install and start `vmsensors-host` (configured via `/etc/vmsensors/host.toml`). It automatically discovers `/run/vmsensors/*.sock` sockets and streams telemetry at 1–2 Hz.

### 3. Install the Windows 11 guest service
Ensure the `virtio-win` (`vioserial`) driver is installed in Windows, then run the installer script (coming in Phase 3):

```powershell
.\install.ps1
```

### 4. Verify live counters in PowerShell

```powershell
Get-Counter '\Host CPU Core(*)\Frequency (MHz)'
Get-Counter '\Host CPU Core(*)\Temperature (0.1 C)'
Get-Counter '\Host Storage(*)\Temperature (0.1 C)'
Get-Counter '\Host Fans(*)\Speed (RPM)'
```

---

## Documentation

- [Implementation Plan & Architecture](docs/PLAN.md)
- [Contributor & Agent Guidelines](AGENTS.md)

## Building from Source

```bash
cargo test --workspace
```
