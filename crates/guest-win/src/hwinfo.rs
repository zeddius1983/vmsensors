//! Optional HWiNFO64 Custom Sensors registry exporter.
//!
//! Writes native floating-point host telemetry under HWiNFO64's Custom Sensors layout:
//! `HKEY_USERS\<ActiveUserSID>\Software\HWiNFO64\Sensors\Custom\<Group>\<Type><Index>`
//! with `Name` (`REG_SZ`) and `Value` (`REG_SZ`, dot-decimal formatted).
//!
//! When running interactively (`--console`), falls back to `HKEY_CURRENT_USER` if
//! `WTSQueryUserToken` is unavailable without `SE_TCB_NAME`.

use std::collections::HashMap;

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

/// Stateful mapper that allocates stable HWiNFO64 `<Type><Index>` subkeys across frames.
///
/// Once a sensor ID (e.g. `"nvme0:composite"` or `"core:0:clock"`) is assigned an index
/// within its `(group, type_prefix)`, it keeps that exact subkey across subsequent frames
/// even if an earlier sensor transiently disappears.
#[derive(Debug, Default)]
pub struct HwinfoMapper {
    assigned: HashMap<(&'static str, &'static str, String), u32>,
    next_index: HashMap<(&'static str, &'static str), u32>,
}

impl HwinfoMapper {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn subkey(
        &mut self,
        group: &'static str,
        type_prefix: &'static str,
        stable_id: &str,
    ) -> String {
        let key = (group, type_prefix, stable_id.to_string());
        let idx = if let Some(&existing) = self.assigned.get(&key) {
            existing
        } else {
            let next = self.next_index.entry((group, type_prefix)).or_insert(0);
            let idx = *next;
            *next += 1;
            self.assigned.insert(key, idx);
            idx
        };
        format!("{type_prefix}{idx}")
    }

    /// Projects a [`TelemetryFrame`] into HWiNFO64 entries using stable subkeys.
    pub fn project(&mut self, frame: &TelemetryFrame) -> Vec<HwinfoEntry> {
        let mut entries = Vec::new();

        // 1. Host CPU Package (fixed stable slots)
        if let Some(pkg) = &frame.cpu_package {
            let group = "Host CPU Package";

            if let Some(t) = pkg.temp_c.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: self.subkey(group, "Temp", "pkg:temp"),
                    name: "Package Temperature".to_string(),
                    value: format!("{t:.1}"),
                });
            }
            if let Some(w) = pkg.power_w.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: self.subkey(group, "Power", "pkg:power"),
                    name: "Package Power".to_string(),
                    value: format!("{w:.2}"),
                });
            }
            if let Some(ppt) = pkg.ppt_w.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: self.subkey(group, "Power", "pkg:ppt"),
                    name: "PPT".to_string(),
                    value: format!("{ppt:.2}"),
                });
            }
            if let Some(soc) = pkg.soc_power_w.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: self.subkey(group, "Power", "pkg:soc_power"),
                    name: "SoC Power".to_string(),
                    value: format!("{soc:.2}"),
                });
            }
            if let Some(tdc) = pkg.tdc_a.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: self.subkey(group, "Current", "pkg:tdc"),
                    name: "TDC".to_string(),
                    value: format!("{tdc:.2}"),
                });
            }
            if let Some(edc) = pkg.edc_a.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: self.subkey(group, "Current", "pkg:edc"),
                    name: "EDC".to_string(),
                    value: format!("{edc:.2}"),
                });
            }
            if let Some(mhz) = pkg.peak_freq_mhz {
                entries.push(HwinfoEntry {
                    group,
                    subkey: self.subkey(group, "Clock", "pkg:peak_freq"),
                    name: "Peak Frequency".to_string(),
                    value: mhz.to_string(),
                });
            }
            if let Some(load) = pkg.load_pct.filter(|v| v.is_finite()) {
                entries.push(HwinfoEntry {
                    group,
                    subkey: self.subkey(group, "Usage", "pkg:load"),
                    name: "Total CPU Load".to_string(),
                    value: format!("{load:.1}"),
                });
            }
        }

        // 2. Host CPU Cores (keyed by core ID + metric)
        if !frame.cpu_cores.is_empty() {
            let group = "Host CPU Cores";

            for core in &frame.cpu_cores {
                if let Some(mhz) = core.freq_mhz {
                    let id = format!("core:{}:clock", core.id);
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Clock", &id),
                        name: format!("Core {:02} Clock", core.id),
                        value: mhz.to_string(),
                    });
                }
                if let Some(eff) = core.eff_freq_mhz {
                    let id = format!("core:{}:eff_clock", core.id);
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Clock", &id),
                        name: format!("Core {:02} Effective Clock", core.id),
                        value: eff.to_string(),
                    });
                }
                if let Some(t) = core.temp_c.filter(|v| v.is_finite()) {
                    let id = format!("core:{}:temp", core.id);
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Temp", &id),
                        name: format!("Core {:02} Temperature", core.id),
                        value: format!("{t:.1}"),
                    });
                }
                if let Some(load) = core.load_pct.filter(|v| v.is_finite()) {
                    let id = format!("core:{}:load", core.id);
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Usage", &id),
                        name: format!("Core {:02} Load", core.id),
                        value: format!("{load:.1}"),
                    });
                }
                if let Some(mv) = core.voltage_mv {
                    let id = format!("core:{}:volt", core.id);
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Volt", &id),
                        name: format!("Core {:02} Voltage", core.id),
                        value: format!("{:.3}", f64::from(mv) / 1000.0),
                    });
                }
                if let Some(mw) = core.power_mw {
                    let id = format!("core:{}:power", core.id);
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Power", &id),
                        name: format!("Core {:02} Power", core.id),
                        value: format!("{:.2}", f64::from(mw) / 1000.0),
                    });
                }
            }
        }

        // 3. Storage, Fans, and Generic Sensors (keyed by SensorReading.id)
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
                    let group = "Host Storage";
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Temp", &reading.id),
                        name,
                        value: format!("{:.1}", reading.value),
                    });
                }
                SensorKind::FanRpm => {
                    let group = "Host Fans";
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Fan", &reading.id),
                        name,
                        value: format!("{:.0}", reading.value.max(0.0)),
                    });
                }
                SensorKind::Temperature => {
                    let group = "Host Sensors";
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Temp", &reading.id),
                        name,
                        value: format!("{:.1}", reading.value),
                    });
                }
                SensorKind::VoltageMv => {
                    // HWiNFO64 `Volt*` sensors expect Volts (V).
                    let group = "Host Sensors";
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Volt", &reading.id),
                        name,
                        value: format!("{:.3}", reading.value / 1000.0),
                    });
                }
                SensorKind::PowerW => {
                    let group = "Host Sensors";
                    entries.push(HwinfoEntry {
                        group,
                        subkey: self.subkey(group, "Power", &reading.id),
                        name,
                        value: format!("{:.2}", reading.value),
                    });
                }
            }
        }

        entries
    }
}

/// Projects a single [`TelemetryFrame`] into HWiNFO64 Custom Sensor registry entries.
#[must_use]
pub fn build_hwinfo_entries(frame: &TelemetryFrame) -> Vec<HwinfoEntry> {
    HwinfoMapper::new().project(frame)
}

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_void;

    use anyhow::{bail, Result};
    use tracing::{debug, info, warn};
    use vmsensors_protocol::TelemetryFrame;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, ERROR_NO_MORE_ITEMS, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_USER};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegEnumKeyExW, RegOpenKeyExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, HKEY_USERS, KEY_ENUMERATE_SUB_KEYS, KEY_SET_VALUE, KEY_WRITE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};

    use super::{HwinfoEntry, HwinfoMapper};
    use crate::perflib::TelemetryExporter;

    const CUSTOM_SUBKEY: &str = r"Software\HWiNFO64\Sensors\Custom";
    const NO_ACTIVE_SESSION: u32 = 0xFFFF_FFFF;
    const OWNED_GROUPS: &[&str] = &[
        "Host CPU Package",
        "Host CPU Cores",
        "Host Storage",
        "Host Fans",
        "Host Sensors",
    ];

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum TargetHive {
        UserSid(String),
        CurrentUser,
    }

    /// Registry exporter writing live telemetry to HWiNFO64 Custom Sensors.
    pub struct HwinfoExporter {
        prefer_current_user_fallback: bool,
        last_target: Option<TargetHive>,
        mapper: HwinfoMapper,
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
                mapper: HwinfoMapper::new(),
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
                self.mapper = HwinfoMapper::new();
                // Zero any persisted pre-restart/pre-crash sensor values in our owned groups
                // so sensors absent in the new session never display stale values.
                zero_persisted_groups(&target);
                self.last_target = Some(target.clone());
            }

            let entries = self.mapper.project(frame);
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

            if self.last_target.is_none() {
                zero_persisted_groups(&target);
                self.last_target = Some(target);
                return Ok(());
            }

            for rel in &self.active_paths {
                zero_path(&target, rel);
            }

            Ok(())
        }
    }

    fn zero_persisted_groups(target: &TargetHive) {
        for group in OWNED_GROUPS {
            let (root, group_subkey) = match target {
                TargetHive::UserSid(sid) => (HKEY_USERS, format!(r"{sid}\{CUSTOM_SUBKEY}\{group}")),
                TargetHive::CurrentUser => (HKEY_CURRENT_USER, format!(r"{CUSTOM_SUBKEY}\{group}")),
            };
            let wide: Vec<u16> = group_subkey.encode_utf16().chain(Some(0)).collect();
            let mut hkey = HKEY::default();
            let status = unsafe {
                RegOpenKeyExW(
                    root,
                    PCWSTR(wide.as_ptr()),
                    0,
                    KEY_ENUMERATE_SUB_KEYS,
                    &mut hkey,
                )
            };
            if status.is_err() {
                continue;
            }
            let group_key = OwnedRegKey(hkey);

            let mut index = 0u32;
            let mut name_buf = [0u16; 256];
            loop {
                let mut name_len = name_buf.len() as u32;
                let enum_status = unsafe {
                    RegEnumKeyExW(
                        group_key.0,
                        index,
                        PWSTR(name_buf.as_mut_ptr()),
                        &mut name_len,
                        None,
                        PWSTR::null(),
                        None,
                        None,
                    )
                };
                if enum_status == ERROR_NO_MORE_ITEMS || enum_status.is_err() {
                    break;
                }
                let subkey_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                if !subkey_name.is_empty() {
                    zero_path(target, &format!(r"{group}\{subkey_name}"));
                }
                index += 1;
            }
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

    #[test]
    fn keeps_sensor_subkeys_stable_when_earlier_sensor_disappears() {
        let mut mapper = HwinfoMapper::new();

        let frame1 = TelemetryFrame {
            v: 1,
            ts_ms: 1000,
            cpu_package: None,
            cpu_cores: Vec::new(),
            sensors: vec![
                SensorReading {
                    id: "nvme0:composite".into(),
                    chip: "nvme".into(),
                    label: "nvme0 Composite".into(),
                    kind: SensorKind::StorageTemp,
                    value: 40.0,
                },
                SensorReading {
                    id: "nvme1:composite".into(),
                    chip: "nvme".into(),
                    label: "nvme1 Composite".into(),
                    kind: SensorKind::StorageTemp,
                    value: 35.0,
                },
            ],
        };
        let e1 = mapper.project(&frame1);
        assert_eq!(e1[0].subkey, "Temp0");
        assert_eq!(e1[1].subkey, "Temp1");

        // Drive 0 transiently disappears in frame 2; Drive 1 must remain at Temp1.
        let frame2 = TelemetryFrame {
            v: 1,
            ts_ms: 2000,
            cpu_package: None,
            cpu_cores: Vec::new(),
            sensors: vec![SensorReading {
                id: "nvme1:composite".into(),
                chip: "nvme".into(),
                label: "nvme1 Composite".into(),
                kind: SensorKind::StorageTemp,
                value: 36.5,
            }],
        };
        let e2 = mapper.project(&frame2);
        assert_eq!(e2.len(), 1);
        assert_eq!(e2[0].name, "nvme1 Composite");
        assert_eq!(e2[0].subkey, "Temp1");
        assert_eq!(e2[0].value, "36.5");
    }
}
