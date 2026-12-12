//! Optional HWiNFO64 Custom Sensors registry exporter.
//!
//! Writes native floating-point host telemetry under HWiNFO64's Custom Sensors layout:
//! `HKEY_USERS\<ActiveUserSID>\Software\HWiNFO64\Sensors\Custom\<Group>\<Type><Index>`
//! with `Name` (`REG_SZ`) and `Value` (`REG_SZ`, dot-decimal formatted).
//!
//! When running interactively (`--console`), falls back to `HKEY_CURRENT_USER` if
//! `WTSQueryUserToken` is unavailable without `SE_TCB_NAME`.

use vmsensors_protocol::{SensorKind, TelemetryFrame};

/// Single HWiNFO64 Custom Sensor registry entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwinfoEntry {
    /// Group subkey name (e.g., `"Host CPU Package"`, `"Host Storage"`).
    pub group: &'static str,
    /// Sensor subkey name following HWiNFO64's `<Type><Index>` convention (e.g., `"Temp0"`).
    pub subkey: String,
    /// Human-readable sensor display name (`Name` value).
    pub name: String,
    /// Dot-decimal formatted value string (`Value` value) in canonical HWiNFO64 units.
    pub value: String,
}

/// Projects a [`TelemetryFrame`] into HWiNFO64 Custom Sensor registry entries.
#[must_use]
pub fn build_hwinfo_entries(frame: &TelemetryFrame) -> Vec<HwinfoEntry> {
    let mut entries = Vec::new();

    // 1. Host CPU Package
    if let Some(pkg) = &frame.cpu_package {
        let group = "Host CPU Package";
        let mut temp_idx = 0u32;
        let mut power_idx = 0u32;
        let mut current_idx = 0u32;
        let mut clock_idx = 0u32;
        let mut usage_idx = 0u32;

        if let Some(t) = pkg.temp_c.filter(|v| v.is_finite()) {
            entries.push(HwinfoEntry {
                group,
                subkey: format!("Temp{temp_idx}"),
                name: "Package Temperature".to_string(),
                value: format!("{t:.1}"),
            });
            temp_idx += 1;
        }
        let _ = temp_idx;

        if let Some(w) = pkg.power_w.filter(|v| v.is_finite()) {
            entries.push(HwinfoEntry {
                group,
                subkey: format!("Power{power_idx}"),
                name: "Package Power".to_string(),
                value: format!("{w:.2}"),
            });
            power_idx += 1;
        }
        if let Some(ppt) = pkg.ppt_w.filter(|v| v.is_finite()) {
            entries.push(HwinfoEntry {
                group,
                subkey: format!("Power{power_idx}"),
                name: "PPT".to_string(),
                value: format!("{ppt:.2}"),
            });
            power_idx += 1;
        }
        if let Some(soc) = pkg.soc_power_w.filter(|v| v.is_finite()) {
            entries.push(HwinfoEntry {
                group,
                subkey: format!("Power{power_idx}"),
                name: "SoC Power".to_string(),
                value: format!("{soc:.2}"),
            });
        }
        if let Some(tdc) = pkg.tdc_a.filter(|v| v.is_finite()) {
            entries.push(HwinfoEntry {
                group,
                subkey: format!("Current{current_idx}"),
                name: "TDC".to_string(),
                value: format!("{tdc:.2}"),
            });
            current_idx += 1;
        }
        if let Some(edc) = pkg.edc_a.filter(|v| v.is_finite()) {
            entries.push(HwinfoEntry {
                group,
                subkey: format!("Current{current_idx}"),
                name: "EDC".to_string(),
                value: format!("{edc:.2}"),
            });
        }
        if let Some(mhz) = pkg.peak_freq_mhz {
            entries.push(HwinfoEntry {
                group,
                subkey: format!("Clock{clock_idx}"),
                name: "Peak Frequency".to_string(),
                value: mhz.to_string(),
            });
            clock_idx += 1;
        }
        let _ = clock_idx;

        if let Some(load) = pkg.load_pct.filter(|v| v.is_finite()) {
            entries.push(HwinfoEntry {
                group,
                subkey: format!("Usage{usage_idx}"),
                name: "Total CPU Load".to_string(),
                value: format!("{load:.1}"),
            });
            usage_idx += 1;
        }
        let _ = usage_idx;
    }

    // 2. Host CPU Cores
    if !frame.cpu_cores.is_empty() {
        let group = "Host CPU Cores";
        let mut clock_idx = 0u32;
        let mut temp_idx = 0u32;
        let mut usage_idx = 0u32;
        let mut volt_idx = 0u32;
        let mut power_idx = 0u32;

        for core in &frame.cpu_cores {
            if let Some(mhz) = core.freq_mhz {
                entries.push(HwinfoEntry {
                    group,
                    subkey: format!("Clock{clock_idx}"),
                    name: format!("Core {:02} Clock", core.id),
                    value: mhz.to_string(),
                });
                clock_idx += 1;
            }
            if let Some(eff) = core.eff_freq_mhz {
                entries.push(HwinfoEntry {
                    group,
                    subkey: format!("Clock{clock_idx}"),
                    name: format!("Core {:02} Effective Clock", core.id),
                    value: eff.to_string(),
                });
                clock_idx += 1;
            }
            if let Some(t) = core.temp_c.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: format!("Temp{temp_idx}"),
                    name: format!("Core {:02} Temperature", core.id),
                    value: format!("{t:.1}"),
                });
                temp_idx += 1;
            }
            if let Some(load) = core.load_pct.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: format!("Usage{usage_idx}"),
                    name: format!("Core {:02} Load", core.id),
                    value: format!("{load:.1}"),
                });
                usage_idx += 1;
            }
            if let Some(mv) = core.voltage_mv {
                entries.push(HwinfoEntry {
                    group,
                    subkey: format!("Volt{volt_idx}"),
                    name: format!("Core {:02} Voltage", core.id),
                    value: format!("{:.3}", f64::from(mv) / 1000.0),
                });
                volt_idx += 1;
            }
            if let Some(mw) = core.power_mw {
                entries.push(HwinfoEntry {
                    group,
                    subkey: format!("Power{power_idx}"),
                    name: format!("Core {:02} Power", core.id),
                    value: format!("{:.2}", f64::from(mw) / 1000.0),
                });
                power_idx += 1;
            }
        }
    }

    // 3. Storage, Fans, and Generic Sensors
    let mut storage_temp_idx = 0u32;
    let mut fan_idx = 0u32;
    let mut sensor_temp_idx = 0u32;
    let mut sensor_volt_idx = 0u32;
    let mut sensor_power_idx = 0u32;

    for reading in &frame.sensors {
        if !reading.value.is_finite() {
            continue;
        }
        let name = if reading.label.trim().is_empty() {
            reading.id.clone()
        } else {
            reading.label.trim().to_string()
        };

        match reading.kind {
            SensorKind::StorageTemp => {
                entries.push(HwinfoEntry {
                    group: "Host Storage",
                    subkey: format!("Temp{storage_temp_idx}"),
                    name,
                    value: format!("{:.1}", reading.value),
                });
                storage_temp_idx += 1;
            }
            SensorKind::FanRpm => {
                entries.push(HwinfoEntry {
                    group: "Host Fans",
                    subkey: format!("Fan{fan_idx}"),
                    name,
                    value: format!("{:.0}", reading.value.max(0.0)),
                });
                fan_idx += 1;
            }
            SensorKind::Temperature => {
                entries.push(HwinfoEntry {
                    group: "Host Sensors",
                    subkey: format!("Temp{sensor_temp_idx}"),
                    name,
                    value: format!("{:.1}", reading.value),
                });
                sensor_temp_idx += 1;
            }
            SensorKind::VoltageMv => {
                // HWiNFO64 `Volt*` sensors expect Volts (V).
                entries.push(HwinfoEntry {
                    group: "Host Sensors",
                    subkey: format!("Volt{sensor_volt_idx}"),
                    name,
                    value: format!("{:.3}", reading.value / 1000.0),
                });
                sensor_volt_idx += 1;
            }
            SensorKind::PowerW => {
                entries.push(HwinfoEntry {
                    group: "Host Sensors",
                    subkey: format!("Power{sensor_power_idx}"),
                    name,
                    value: format!("{:.2}", reading.value),
                });
                sensor_power_idx += 1;
            }
        }
    }

    entries
}

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;

    use anyhow::{bail, Result};
    use tracing::{debug, info, warn};
    use vmsensors_protocol::TelemetryFrame;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_USER};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_USERS,
        KEY_SET_VALUE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};

    use super::{build_hwinfo_entries, HwinfoEntry};
    use crate::perflib::TelemetryExporter;

    const CUSTOM_SUBKEY: &str = r"Software\HWiNFO64\Sensors\Custom";
    const NO_ACTIVE_SESSION: u32 = 0xFFFF_FFFF;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum TargetHive {
        UserSid(String),
        CurrentUser,
    }

    /// Registry exporter writing live telemetry to HWiNFO64 Custom Sensors.
    pub struct HwinfoExporter {
        prefer_current_user_fallback: bool,
        last_target: Option<TargetHive>,
        known_names: HashMap<String, String>,
        active_paths: HashSet<String>,
    }

    impl HwinfoExporter {
        /// Creates a new HWiNFO64 registry exporter.
        ///
        /// Set `prefer_current_user_fallback = true` when running in `--console` mode
        /// (interactive user without `SE_TCB_NAME`).
        #[must_use]
        pub fn new(prefer_current_user_fallback: bool) -> Self {
            Self {
                prefer_current_user_fallback,
                last_target: None,
                known_names: HashMap::new(),
                active_paths: HashSet::new(),
            }
        }

        fn resolve_target(&self) -> Option<TargetHive> {
            if let Some(sid) = active_console_user_sid() {
                return Some(TargetHive::UserSid(sid));
            }
            if self.prefer_current_user_fallback {
                return Some(TargetHive::CurrentUser);
            }
            None
        }

        fn write_entry(&mut self, target: &TargetHive, entry: &HwinfoEntry) -> Result<()> {
            let (root, full_subkey) = match target {
                TargetHive::UserSid(sid) => (
                    HKEY_USERS,
                    format!(r"{sid}\{CUSTOM_SUBKEY}\{}\{}", entry.group, entry.subkey),
                ),
                TargetHive::CurrentUser => (
                    HKEY_CURRENT_USER,
                    format!(r"{CUSTOM_SUBKEY}\{}\{}", entry.group, entry.subkey),
                ),
            };

            let key = create_reg_key(root, &full_subkey)?;
            let needs_name = self
                .known_names
                .get(&full_subkey)
                .is_none_or(|prev| prev != &entry.name);

            if needs_name {
                set_reg_sz(key.0, "Name", &entry.name)?;
                self.known_names
                    .insert(full_subkey.clone(), entry.name.clone());
            }
            set_reg_sz(key.0, "Value", &entry.value)?;
            Ok(())
        }
    }

    impl TelemetryExporter for HwinfoExporter {
        fn publish(&mut self, frame: &TelemetryFrame) -> Result<()> {
            let Some(target) = self.resolve_target() else {
                debug!("no active console user session; skipping HWiNFO64 registry export");
                return Ok(());
            };

            if self.last_target.as_ref() != Some(&target) {
                info!(?target, "HWiNFO64 registry target resolved");
                self.known_names.clear();
                self.active_paths.clear();
                self.last_target = Some(target.clone());
            }

            let entries = build_hwinfo_entries(frame);
            let mut new_paths = HashSet::with_capacity(entries.len());

            for entry in &entries {
                if let Err(err) = self.write_entry(&target, entry) {
                    warn!(
                        group = entry.group,
                        subkey = %entry.subkey,
                        error = %err,
                        "failed to write HWiNFO64 custom sensor"
                    );
                } else {
                    let rel = format!(r"{}\{}", entry.group, entry.subkey);
                    new_paths.insert(rel);
                }
            }

            // Zero values for sensors that were present previously but absent in this frame
            // so HWiNFO64 never displays frozen readings when a collector degrades transiently.
            for removed in self.active_paths.difference(&new_paths) {
                zero_path(&target, removed);
            }
            self.active_paths = new_paths;

            Ok(())
        }

        fn clear_stale(&mut self) -> Result<()> {
            let Some(target) = self.last_target.clone().or_else(|| self.resolve_target()) else {
                return Ok(());
            };

            for rel in &self.active_paths {
                zero_path(&target, rel);
            }

            Ok(())
        }
    }

    fn zero_path(target: &TargetHive, rel: &str) {
        let (root, full_subkey) = match target {
            TargetHive::UserSid(sid) => (HKEY_USERS, format!(r"{sid}\{CUSTOM_SUBKEY}\{rel}")),
            TargetHive::CurrentUser => (HKEY_CURRENT_USER, format!(r"{CUSTOM_SUBKEY}\{rel}")),
        };
        if let Ok(key) = create_reg_key(root, &full_subkey) {
            let _ = set_reg_sz(key.0, "Value", "0");
        }
    }

    struct OwnedRegKey(HKEY);

    impl Drop for OwnedRegKey {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn create_reg_key(root: HKEY, subkey: &str) -> Result<OwnedRegKey> {
        let wide: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
        let mut hkey = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                root,
                PCWSTR(wide.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE | KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if status.is_err() {
            bail!("RegCreateKeyExW({subkey}) failed: {:?}", status);
        }
        Ok(OwnedRegKey(hkey))
    }

    fn set_reg_sz(hkey: HKEY, value_name: &str, data: &str) -> Result<()> {
        let name_wide: Vec<u16> = value_name.encode_utf16().chain(Some(0)).collect();
        let data_wide: Vec<u16> = data.encode_utf16().chain(Some(0)).collect();
        let bytes = unsafe {
            std::slice::from_raw_parts(data_wide.as_ptr().cast::<u8>(), data_wide.len() * 2)
        };
        let status =
            unsafe { RegSetValueExW(hkey, PCWSTR(name_wide.as_ptr()), 0, REG_SZ, Some(bytes)) };
        if status.is_err() {
            bail!("RegSetValueExW({value_name}) failed: {:?}", status);
        }
        Ok(())
    }

    /// Resolves the SID string (`S-1-5-21-...`) of the active interactive console user.
    fn active_console_user_sid() -> Option<String> {
        let session_id = unsafe { WTSGetActiveConsoleSessionId() };
        if session_id == NO_ACTIVE_SESSION {
            return None;
        }

        let mut token = HANDLE::default();
        if unsafe { WTSQueryUserToken(session_id, &mut token) }.is_err() {
            return None;
        }

        let sid_str = token_to_sid_string(token);
        unsafe {
            let _ = CloseHandle(token);
        }
        sid_str
    }

    fn token_to_sid_string(token: HANDLE) -> Option<String> {
        let mut needed: u32 = 0;
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
        if needed == 0 {
            return None;
        }

        let mut buf = vec![0u8; needed as usize];
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast::<c_void>()),
                needed,
                &mut needed,
            )
        }
        .is_err()
        {
            return None;
        }

        let token_user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
        let mut sid_ptr = PWSTR::null();
        if unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_ptr) }.is_err() {
            return None;
        }

        let sid_string = unsafe { sid_ptr.to_string().ok() };
        unsafe {
            let _ = LocalFree(HLOCAL(sid_ptr.0.cast::<c_void>()));
        }
        sid_string
    }
}

#[cfg(windows)]
pub use imp::HwinfoExporter;

#[cfg(test)]
mod tests {
    use super::*;
    use vmsensors_protocol::{CpuCore, CpuPackage, SensorReading};

    #[test]
    fn builds_hwinfo_entries_with_canonical_units_and_indices() {
        let frame = TelemetryFrame {
            v: 1,
            ts_ms: 1000,
            cpu_package: Some(CpuPackage {
                load_pct: Some(18.4),
                temp_c: Some(47.4),
                power_w: Some(68.5),
                ppt_w: Some(68.5),
                tdc_a: Some(42.1),
                edc_a: Some(71.0),
                soc_power_w: Some(11.2),
                peak_freq_mhz: Some(5450),
            }),
            cpu_cores: vec![CpuCore {
                id: 0,
                freq_mhz: Some(5425),
                eff_freq_mhz: Some(4120),
                temp_c: Some(51.8),
                load_pct: Some(42.0),
                voltage_mv: Some(1245),
                power_mw: Some(4820),
            }],
            sensors: vec![
                SensorReading {
                    id: "nvme0:composite".into(),
                    chip: "nvme".into(),
                    label: "nvme0 Composite".into(),
                    kind: SensorKind::StorageTemp,
                    value: 39.9,
                },
                SensorReading {
                    id: "nct6799:fan2".into(),
                    chip: "nct6799".into(),
                    label: "CPU Fan".into(),
                    kind: SensorKind::FanRpm,
                    value: 1120.0,
                },
                SensorReading {
                    id: "zensmu:vddcr_soc".into(),
                    chip: "zensmu".into(),
                    label: "VDDCR SoC".into(),
                    kind: SensorKind::VoltageMv,
                    value: 1245.0,
                },
                SensorReading {
                    id: "amdgpu:power1".into(),
                    chip: "amdgpu".into(),
                    label: "iGPU PPT".into(),
                    kind: SensorKind::PowerW,
                    value: 22.5,
                },
            ],
        };

        let entries = build_hwinfo_entries(&frame);

        assert!(entries.contains(&HwinfoEntry {
            group: "Host CPU Package",
            subkey: "Temp0".into(),
            name: "Package Temperature".into(),
            value: "47.4".into(),
        }));
        assert!(entries.contains(&HwinfoEntry {
            group: "Host CPU Package",
            subkey: "Power0".into(),
            name: "Package Power".into(),
            value: "68.50".into(),
        }));
        assert!(entries.contains(&HwinfoEntry {
            group: "Host CPU Cores",
            subkey: "Volt0".into(),
            name: "Core 00 Voltage".into(),
            value: "1.245".into(),
        }));
        assert!(entries.contains(&HwinfoEntry {
            group: "Host CPU Cores",
            subkey: "Power0".into(),
            name: "Core 00 Power".into(),
            value: "4.82".into(),
        }));
        assert!(entries.contains(&HwinfoEntry {
            group: "Host Storage",
            subkey: "Temp0".into(),
            name: "nvme0 Composite".into(),
            value: "39.9".into(),
        }));
        assert!(entries.contains(&HwinfoEntry {
            group: "Host Fans",
            subkey: "Fan0".into(),
            name: "CPU Fan".into(),
            value: "1120".into(),
        }));
        assert!(entries.contains(&HwinfoEntry {
            group: "Host Sensors",
            subkey: "Volt0".into(),
            name: "VDDCR SoC".into(),
            value: "1.245".into(),
        }));
        assert!(entries.contains(&HwinfoEntry {
            group: "Host Sensors",
            subkey: "Power0".into(),
            name: "iGPU PPT".into(),
            value: "22.50".into(),
        }));
    }
}
