# vmsensors

**Stream Linux KVM hypervisor hardware telemetry into Windows 11 guests as native Windows Performance Counters (Perflib v2) and optional HWiNFO64 Custom Sensors.**

`vmsensors` lets you monitor real host CPU temperatures, power/PPT/TDC/EDC, per-core clocks and load, NVMe temperatures, and chassis/CPU fan speeds directly inside your Windows 11 VM—using standard tools like `perfmon.exe`, PowerShell `Get-Counter`, RTSS (`PerfCounter.dll`), and HWiNFO64—over a low-overhead `virtio-serial` channel with no network exposure required.

---

## Features

- **AMD Ryzen deep telemetry**: Package temperature (`Tctl`), CCD temperatures (`Tccd1`/`Tccd2`), `PPT`/`TDC`/`EDC`, and `VDDCR SoC` via [`zensmu`](https://github.com/brauliobo/zensmu) (`zensmu telemetry --json`), degrading gracefully when unavailable.
- **Standard Linux sensors**: Per-core CPU utilization (`/proc/stat`), CPU frequencies (`cpufreq`), and NVMe / fan / motherboard temperature, voltage, and power sensors (`/sys/class/hwmon`) with glob allow/deny filtering and custom friendly labels.
- **Zero-network transport**: Streams lightweight newline-delimited JSON (NDJSON) over `virtio-serial` (`org.vmsensors.v1`). QEMU binds `/run/vmsensors/<vm>.sock`, so VMs boot independently of the host daemon and reconnect automatically across reboots or daemon restarts.
- **Native Windows Performance Counters (Perflib v2)**: Exposes `Host CPU Package`, `Host CPU Core`, `Host Storage`, `Host Fans`, and `Host Sensors` counter sets with zero callback overhead for `perfmon.exe`, PowerShell, and RTSS overlays.
- **Optional HWiNFO64 Custom Sensors**: Opt-in registry exporter (`hwinfo_export = true`) that resolves the active interactive console user's SID from Session 0 and publishes native floating-point sensors (`°C`, `W`, `A`, `V`, `MHz`, `RPM`, `%`) directly into HWiNFO64.
- **VFIO-friendly & low overhead**: Single-threaded Tokio runtime (~2 MB RSS), skips polling when no VMs are connected, skips `nohz_full`/isolated cores in `cpufreq` by default (`skip_isolated = true`) to avoid IPIs, and runs with `Nice=19`, `IOSchedulingClass=idle`, `CPUSchedulingPolicy=batch`, and `CPUAffinity=` in systemd.

---

## Architecture

```text
Linux Host (vmsensors-host)                 Windows 11 Guest (vmsensors-win)
  zensmu / hwmon / proc_stat                  \\.\Global\org.vmsensors.v1
             │                                             │
             └──► /run/vmsensors/<vm>.sock ══virtio-serial══┴──► Perflib v2 (PerfMon / RTSS)
                                                           └──► HWiNFO64 Custom Sensors (optional)
```

---

## Quickstart

### 1. Configure libvirt VM channel
Add a `virtio-serial` Unix socket channel to your Windows 11 VM XML (QEMU binds the socket; requires `virtio-win` `vioserial` driver inside Windows):

```xml
<channel type="unix">
  <source mode="bind" path="/run/vmsensors/win11.sock"/>
  <target type="virtio" name="org.vmsensors.v1"/>
</channel>
```

### 2. Install & start `vmsensors-host` on the Linux hypervisor
Download `vmsensors-host-<version>-linux-x86_64.tar.gz` from [GitHub Releases](https://github.com/zeddius1983/vmsensors/releases), extract it, and install:

```bash
sudo install -m 0755 vmsensors-host /usr/local/bin/vmsensors-host
sudo mkdir -p /etc/vmsensors
sudo install -m 0644 host.example.toml /etc/vmsensors/host.toml
sudo install -m 0644 vmsensors-host.service /etc/systemd/system/vmsensors-host.service

# Create an unprivileged service user in the kvm/libvirt-qemu group
sudo useradd --system --no-create-home --shell /usr/sbin/nologin --gid kvm vmsensors

# Recommended on VFIO hosts: pin the daemon strictly to housekeeping CPU cores
sudo mkdir -p /etc/systemd/system/vmsensors-host.service.d
sudo tee /etc/systemd/system/vmsensors-host.service.d/override.conf >/dev/null <<'EOF'
[Service]
Group=kvm
CPUAffinity=0 1
EOF

sudo systemctl daemon-reload
sudo systemctl enable --now vmsensors-host.service
```

> **VFIO tuning tips (`/etc/vmsensors/host.toml`)**:
> - `cpufreq.skip_isolated = true` (default) prevents `amd-pstate-epp` / `acpi-cpufreq` sysfs reads from sending IPIs to `nohz_full`/isolated VM cores. Set `skip_isolated = false` if you want per-core clocks for isolated cores too.
> - `hwmon.deny = ["asusec:*"]` (default in `host.example.toml`) avoids slow ACPI EC polling; you can also set a tight `hwmon.allow` list.

### 3. Install `vmsensors-win` in the Windows 11 guest
Download and extract `vmsensors-win-<version>-windows-x86_64.zip` from [GitHub Releases](https://github.com/zeddius1983/vmsensors/releases), then run in an elevated PowerShell:

```powershell
.\install.ps1
```

### 4. Verify live telemetry in Windows 11

**PowerShell (`Get-Counter`)**:
```powershell
Get-Counter '\Host CPU Package\Temperature (0.1 C)', '\Host CPU Package\Power (mW)', '\Host Storage(*)\Temperature (0.1 C)', '\Host Fans(*)\Speed (RPM)' -Continuous
```
> **Perflib scaling note**: Windows `perf_counter_rawcount` counters are integer-only (`u32`). Temperatures are reported in tenths of a degree Celsius (e.g. `474` = `47.4 °C`) with `defaultScale = -1` so `perfmon.exe` graphs them at `47.4`. In RTSS `PerfCounter.dll`, set the scale multiplier to `0.1`.

**Optional HWiNFO64 Custom Sensors (native floats)**:
1. Edit `%ProgramData%\vmsensors\guest.toml` and set `hwinfo_export = true`.
2. Restart the service: `Restart-Service vmsensors`.
3. Open (or restart) **HWiNFO64 (Sensors-only)** — five **`Host *`** groups (`Host CPU Package`, `Host CPU Cores`, `Host Storage`, `Host Fans`, `Host Sensors`) will appear with native floating-point values and units.

---

## Documentation

- [Implementation Plan & Architecture](docs/PLAN.md)
- [Contributor & Agent Guidelines](AGENTS.md)

## Building from Source

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
