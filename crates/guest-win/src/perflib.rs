//! Windows Performance Counters (Perflib v2) push provider.
//!
//! Uses `PerfStartProvider`, `PerfSetCounterSetInfo`, `PerfCreateInstance`,
//! `PerfSetULongCounterValue`, and `PerfDeleteInstance` from `advapi32.dll`.

use anyhow::Result;
use vmsensors_protocol::TelemetryFrame;

/// Sink trait implemented by telemetry exporters (Perflib v2, HWiNFO64, console logger).
pub trait TelemetryExporter {
    /// Publishes a freshly received [`TelemetryFrame`].
    fn publish(&mut self, frame: &TelemetryFrame) -> Result<()>;

    /// Clears/zeros active counter values when the host stream goes stale.
    fn clear_stale(&mut self) -> Result<()>;
}

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, HashSet};
    use std::mem::size_of;

    use anyhow::{bail, Result};
    use tracing::warn;
    use vmsensors_protocol::TelemetryFrame;
    use windows::core::{GUID, PCWSTR};
    use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
    use windows::Win32::System::Performance::{
        PerfCreateInstance, PerfDeleteInstance, PerfSetCounterSetInfo, PerfSetULongCounterValue,
        PerfStartProvider, PerfStopProvider, PERF_COUNTERSET_INFO, PERF_COUNTERSET_INSTANCE,
        PERF_COUNTERSET_MULTI_INSTANCES, PERF_COUNTERSET_SINGLE_INSTANCE, PERF_COUNTER_INFO,
        PERF_DETAIL_NOVICE,
    };

    /// `PERF_COUNTER_RAWCOUNT` from `winperf.h` (`PERF_SIZE_DWORD | PERF_TYPE_NUMBER | PERF_NUMBER_DECIMAL`).
    const PERF_COUNTER_RAWCOUNT: u32 = 0x0001_0000;

    use super::TelemetryExporter;
    use crate::mapping::{
        cpu_core_ids, cpu_package_ids, fan_ids, sensor_ids, storage_ids, CounterSnapshot,
        ScaledCpuPackage,
    };

    // GUIDs matching manifest/vmsensors.man and mapping::guids.
    const PROVIDER_GUID: GUID = GUID::from_u128(0x6f8b3c10_4e2a_4b91_9a10_5c8e2f4a0000);
    const CPU_PACKAGE_GUID: GUID = GUID::from_u128(0x6f8b3c10_4e2a_4b91_9a10_5c8e2f4a0001);
    const CPU_CORE_GUID: GUID = GUID::from_u128(0x6f8b3c10_4e2a_4b91_9a10_5c8e2f4a0002);
    const STORAGE_GUID: GUID = GUID::from_u128(0x6f8b3c10_4e2a_4b91_9a10_5c8e2f4a0003);
    const FANS_GUID: GUID = GUID::from_u128(0x6f8b3c10_4e2a_4b91_9a10_5c8e2f4a0004);
    const SENSORS_GUID: GUID = GUID::from_u128(0x6f8b3c10_4e2a_4b91_9a10_5c8e2f4a0005);

    #[repr(C)]
    struct CounterSetTemplate<const N: usize> {
        info: PERF_COUNTERSET_INFO,
        counters: [PERF_COUNTER_INFO; N],
    }

    fn make_counter_info(counter_id: u32, default_scale: i32) -> PERF_COUNTER_INFO {
        PERF_COUNTER_INFO {
            CounterId: counter_id,
            Type: PERF_COUNTER_RAWCOUNT,
            Attrib: 0,
            Size: size_of::<u32>() as u32,
            DetailLevel: PERF_DETAIL_NOVICE.0,
            Scale: default_scale,
            Offset: 0,
        }
    }

    fn register_set<const N: usize>(
        provider: HANDLE,
        set_guid: GUID,
        instance_type: u32,
        counters: [PERF_COUNTER_INFO; N],
    ) -> Result<()> {
        let mut template = CounterSetTemplate {
            info: PERF_COUNTERSET_INFO {
                CounterSetGuid: set_guid,
                ProviderGuid: PROVIDER_GUID,
                NumCounters: N as u32,
                InstanceType: instance_type,
            },
            counters,
        };

        let status = unsafe {
            PerfSetCounterSetInfo(
                provider,
                &mut template.info as *mut PERF_COUNTERSET_INFO,
                size_of::<CounterSetTemplate<N>>() as u32,
            )
        };
        if status != ERROR_SUCCESS.0 {
            bail!("PerfSetCounterSetInfo failed with Win32 error {status}");
        }
        Ok(())
    }

    struct InstancePool {
        guid: GUID,
        next_id: u32,
        entries: HashMap<String, (String, *mut PERF_COUNTERSET_INSTANCE)>,
    }

    impl InstancePool {
        fn new(guid: GUID) -> Self {
            Self {
                guid,
                next_id: 1,
                entries: HashMap::new(),
            }
        }

        fn get_or_create(
            &mut self,
            provider: HANDLE,
            key: &str,
            display_name: &str,
        ) -> Option<*mut PERF_COUNTERSET_INSTANCE> {
            if let Some((existing_name, ptr)) = self.entries.get(key) {
                if existing_name == display_name {
                    return Some(*ptr);
                }
                let ptr = *ptr;
                unsafe {
                    let _ = PerfDeleteInstance(provider, ptr);
                }
                self.entries.remove(key);
            }

            let wide: Vec<u16> = display_name.encode_utf16().chain(Some(0)).collect();
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);

            let ptr =
                unsafe { PerfCreateInstance(provider, &self.guid, PCWSTR(wide.as_ptr()), id) };
            if ptr.is_null() {
                warn!(instance = display_name, "PerfCreateInstance returned null");
                return None;
            }
            self.entries
                .insert(key.to_string(), (display_name.to_string(), ptr));
            Some(ptr)
        }

        fn retain_keys(&mut self, provider: HANDLE, active: &HashSet<String>) {
            self.entries.retain(|key, (_, ptr)| {
                if active.contains(key) {
                    true
                } else {
                    unsafe {
                        let _ = PerfDeleteInstance(provider, *ptr);
                    }
                    false
                }
            });
        }

        fn clear_all(&mut self, provider: HANDLE) {
            for (_, (_, ptr)) in self.entries.drain() {
                unsafe {
                    let _ = PerfDeleteInstance(provider, ptr);
                }
            }
        }

        fn iter_instances(&self) -> impl Iterator<Item = *mut PERF_COUNTERSET_INSTANCE> + '_ {
            self.entries.values().map(|(_, ptr)| *ptr)
        }
    }

    /// Active Windows Perflib v2 provider publishing `vmsensors` counter sets.
    pub struct PerflibProvider {
        handle: HANDLE,
        package_inst: *mut PERF_COUNTERSET_INSTANCE,
        cores: InstancePool,
        storage: InstancePool,
        fans: InstancePool,
        sensors: InstancePool,
    }

    impl PerflibProvider {
        /// Starts the Perflib v2 provider and registers all 5 `vmsensors` counter sets.
        pub fn start() -> Result<Self> {
            let mut handle = HANDLE::default();
            let status = unsafe { PerfStartProvider(&PROVIDER_GUID, None, &mut handle) };
            if status != ERROR_SUCCESS.0 {
                bail!("PerfStartProvider failed with Win32 error {status}");
            }

            if let Err(err) = register_all_sets(handle) {
                unsafe {
                    let _ = PerfStopProvider(handle);
                }
                return Err(err);
            }

            let pkg_name: Vec<u16> = "Package".encode_utf16().chain(Some(0)).collect();
            let package_inst = unsafe {
                PerfCreateInstance(handle, &CPU_PACKAGE_GUID, PCWSTR(pkg_name.as_ptr()), 1)
            };
            if package_inst.is_null() {
                unsafe {
                    let _ = PerfStopProvider(handle);
                }
                bail!("PerfCreateInstance failed for Host CPU Package");
            }

            Ok(Self {
                handle,
                package_inst,
                cores: InstancePool::new(CPU_CORE_GUID),
                storage: InstancePool::new(STORAGE_GUID),
                fans: InstancePool::new(FANS_GUID),
                sensors: InstancePool::new(SENSORS_GUID),
            })
        }

        fn set_u32(&self, inst: *mut PERF_COUNTERSET_INSTANCE, counter_id: u32, value: u32) {
            unsafe {
                let _ = PerfSetULongCounterValue(self.handle, inst, counter_id, value);
            }
        }

        fn write_package(&self, pkg: &ScaledCpuPackage) {
            self.set_u32(self.package_inst, cpu_package_ids::LOAD_PCT, pkg.load_pct);
            self.set_u32(
                self.package_inst,
                cpu_package_ids::TEMP_DECI_C,
                pkg.temp_deci_c,
            );
            self.set_u32(self.package_inst, cpu_package_ids::POWER_MW, pkg.power_mw);
            self.set_u32(self.package_inst, cpu_package_ids::PPT_MW, pkg.ppt_mw);
            self.set_u32(self.package_inst, cpu_package_ids::TDC_MA, pkg.tdc_ma);
            self.set_u32(self.package_inst, cpu_package_ids::EDC_MA, pkg.edc_ma);
            self.set_u32(
                self.package_inst,
                cpu_package_ids::SOC_POWER_MW,
                pkg.soc_power_mw,
            );
            self.set_u32(
                self.package_inst,
                cpu_package_ids::PEAK_FREQ_MHZ,
                pkg.peak_freq_mhz,
            );
        }
    }

    impl TelemetryExporter for PerflibProvider {
        fn publish(&mut self, frame: &TelemetryFrame) -> Result<()> {
            let snap = CounterSnapshot::from_frame(frame);
            self.write_package(&snap.cpu_package);

            let mut active_cores = HashSet::with_capacity(snap.cpu_cores.len());
            for core in &snap.cpu_cores {
                let key = core.id.to_string();
                if let Some(inst) = self
                    .cores
                    .get_or_create(self.handle, &key, &core.instance_name)
                {
                    self.set_u32(inst, cpu_core_ids::FREQ_MHZ, core.freq_mhz);
                    self.set_u32(inst, cpu_core_ids::EFF_FREQ_MHZ, core.eff_freq_mhz);
                    self.set_u32(inst, cpu_core_ids::TEMP_DECI_C, core.temp_deci_c);
                    self.set_u32(inst, cpu_core_ids::LOAD_PCT, core.load_pct);
                    self.set_u32(inst, cpu_core_ids::VOLTAGE_MV, core.voltage_mv);
                    self.set_u32(inst, cpu_core_ids::POWER_MW, core.power_mw);
                }
                active_cores.insert(key);
            }
            self.cores.retain_keys(self.handle, &active_cores);

            let mut active_storage = HashSet::with_capacity(snap.storage.len());
            for item in &snap.storage {
                if let Some(inst) =
                    self.storage
                        .get_or_create(self.handle, &item.id, &item.instance_name)
                {
                    self.set_u32(inst, storage_ids::TEMP_DECI_C, item.temp_deci_c);
                }
                active_storage.insert(item.id.clone());
            }
            self.storage.retain_keys(self.handle, &active_storage);

            let mut active_fans = HashSet::with_capacity(snap.fans.len());
            for item in &snap.fans {
                if let Some(inst) =
                    self.fans
                        .get_or_create(self.handle, &item.id, &item.instance_name)
                {
                    self.set_u32(inst, fan_ids::SPEED_RPM, item.speed_rpm);
                }
                active_fans.insert(item.id.clone());
            }
            self.fans.retain_keys(self.handle, &active_fans);

            let mut active_sensors = HashSet::with_capacity(snap.sensors.len());
            for item in &snap.sensors {
                if let Some(inst) =
                    self.sensors
                        .get_or_create(self.handle, &item.id, &item.instance_name)
                {
                    self.set_u32(inst, sensor_ids::TEMP_DECI_C, item.temp_deci_c);
                    self.set_u32(inst, sensor_ids::VOLTAGE_MV, item.voltage_mv);
                    self.set_u32(inst, sensor_ids::POWER_MW, item.power_mw);
                }
                active_sensors.insert(item.id.clone());
            }
            self.sensors.retain_keys(self.handle, &active_sensors);

            Ok(())
        }

        fn clear_stale(&mut self) -> Result<()> {
            self.write_package(&ScaledCpuPackage::default());

            for inst in self.cores.iter_instances() {
                for id in [
                    cpu_core_ids::FREQ_MHZ,
                    cpu_core_ids::EFF_FREQ_MHZ,
                    cpu_core_ids::TEMP_DECI_C,
                    cpu_core_ids::LOAD_PCT,
                    cpu_core_ids::VOLTAGE_MV,
                    cpu_core_ids::POWER_MW,
                ] {
                    self.set_u32(inst, id, 0);
                }
            }
            for inst in self.storage.iter_instances() {
                self.set_u32(inst, storage_ids::TEMP_DECI_C, 0);
            }
            for inst in self.fans.iter_instances() {
                self.set_u32(inst, fan_ids::SPEED_RPM, 0);
            }
            for inst in self.sensors.iter_instances() {
                for id in [
                    sensor_ids::TEMP_DECI_C,
                    sensor_ids::VOLTAGE_MV,
                    sensor_ids::POWER_MW,
                ] {
                    self.set_u32(inst, id, 0);
                }
            }

            Ok(())
        }
    }

    impl Drop for PerflibProvider {
        fn drop(&mut self) {
            self.cores.clear_all(self.handle);
            self.storage.clear_all(self.handle);
            self.fans.clear_all(self.handle);
            self.sensors.clear_all(self.handle);
            if !self.package_inst.is_null() {
                unsafe {
                    let _ = PerfDeleteInstance(self.handle, self.package_inst);
                }
            }
            unsafe {
                let _ = PerfStopProvider(self.handle);
            }
        }
    }

    fn register_all_sets(provider: HANDLE) -> Result<()> {
        register_set(
            provider,
            CPU_PACKAGE_GUID,
            PERF_COUNTERSET_SINGLE_INSTANCE,
            [
                make_counter_info(cpu_package_ids::LOAD_PCT, 0),
                make_counter_info(cpu_package_ids::TEMP_DECI_C, -1),
                make_counter_info(cpu_package_ids::POWER_MW, 0),
                make_counter_info(cpu_package_ids::PPT_MW, 0),
                make_counter_info(cpu_package_ids::TDC_MA, 0),
                make_counter_info(cpu_package_ids::EDC_MA, 0),
                make_counter_info(cpu_package_ids::SOC_POWER_MW, 0),
                make_counter_info(cpu_package_ids::PEAK_FREQ_MHZ, 0),
            ],
        )?;

        register_set(
            provider,
            CPU_CORE_GUID,
            PERF_COUNTERSET_MULTI_INSTANCES,
            [
                make_counter_info(cpu_core_ids::FREQ_MHZ, 0),
                make_counter_info(cpu_core_ids::EFF_FREQ_MHZ, 0),
                make_counter_info(cpu_core_ids::TEMP_DECI_C, -1),
                make_counter_info(cpu_core_ids::LOAD_PCT, 0),
                make_counter_info(cpu_core_ids::VOLTAGE_MV, 0),
                make_counter_info(cpu_core_ids::POWER_MW, 0),
            ],
        )?;

        register_set(
            provider,
            STORAGE_GUID,
            PERF_COUNTERSET_MULTI_INSTANCES,
            [make_counter_info(storage_ids::TEMP_DECI_C, -1)],
        )?;

        register_set(
            provider,
            FANS_GUID,
            PERF_COUNTERSET_MULTI_INSTANCES,
            [make_counter_info(fan_ids::SPEED_RPM, 0)],
        )?;

        register_set(
            provider,
            SENSORS_GUID,
            PERF_COUNTERSET_MULTI_INSTANCES,
            [
                make_counter_info(sensor_ids::TEMP_DECI_C, -1),
                make_counter_info(sensor_ids::VOLTAGE_MV, 0),
                make_counter_info(sensor_ids::POWER_MW, 0),
            ],
        )?;

        Ok(())
    }
}

#[cfg(windows)]
pub use imp::PerflibProvider;
