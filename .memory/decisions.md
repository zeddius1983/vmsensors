# Design Decisions

## 1. QEMU Binds the Unix Socket (`mode="bind"`), Host Daemon Connects
- **Decision**: QEMU creates `/run/vmsensors/<vm>.sock` on VM start (`mode="bind"`) and removes it on stop. `vmsensors-host` watches `/run/vmsensors/` and connects as a client to each active VM socket.
- **Why**:
  - VMs never fail to boot if `vmsensors-host` is stopped or restarting.
  - VMs can reboot freely without requiring `vmsensors-host` restarts.
  - Supports multiple concurrent VMs naturally via directory watching + per-VM fan-out.

## 2. NDJSON Framing over `virtio-serial` (`org.vmsensors.v1`)
- **Decision**: Stream one UTF-8 JSON object per line (`\n`-terminated) over the `org.vmsensors.v1` virtio-serial port.
- **Why**:
  - Trivially inspectable on the Linux host using `socat`.
  - Self-resynchronizing after VM reboots or mid-frame reconnects: the decoder discards any partial/corrupt line up to the next `\n`.
  - At 1–2 Hz and ~2–4 KB/frame, JSON serialization overhead is negligible compared to binary framing complexity.
  - `Option<T>` fields with `skip_serializing_if = "Option::is_none"` allow graceful degradation across diverse host hardware and forward-compatible schema evolution.

## 3. Windows Perflib v2 Push Model (Over Legacy Perflib v1)
- **Decision**: Expose counters via Perflib v2 (`PerfStartProvider`, `PerfCreateInstance`, `PerfSetULongCounterValue` from `advapi32.dll` using the `windows` crate) and an XML instrumentation manifest (`manifest/vmsensors.man`).
- **Why**:
  - Values are pushed into memory on each incoming frame, so `perfmon.exe`, PowerShell `Get-Counter`, and RTSS `PerfCounter.dll` read instantaneously with zero callback latency.
  - Avoids legacy Perflib v1 DLL injection into consumer processes.

## 4. Optional HWiNFO64 Custom Sensors via `HKEY_USERS\<SID>`
- **Decision**: Support an opt-in HWiNFO64 registry exporter (`hwinfo_export = true`) that resolves the active interactive console user's SID via `WTSGetActiveConsoleSessionId` + `WTSQueryUserToken` and writes under `HKEY_USERS\<SID>\Software\HWiNFO64\Sensors\Custom`.
- **Why**: `vmsensors-win` runs as a Windows Service (`LocalSystem` in Session 0), whereas HWiNFO64 runs interactively and reads the logged-in user's `HKCU`.

## 5. Standalone Repository with Tagged Releases
- **Decision**: Develop `vmsensors` as an independent Rust repository with tagged releases (Linux tarball/`.deb` + Windows zip), making it easy to consume pinned releases from Ansible or other host automation.
- **Why**: Keeps infrastructure automation decoupled from application build/release lifecycles.
