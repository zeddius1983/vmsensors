//! `vmsensors-win` — Windows 11 guest service and `--console` debug runner.

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use vmsensors_win::config::GuestConfig;

#[derive(Debug, Parser)]
#[command(
    name = "vmsensors-win",
    version,
    about = "Windows 11 guest service exposing Linux host telemetry as Perflib v2 counters"
)]
struct Cli {
    /// Path to TOML configuration file (defaults to %ProgramData%\vmsensors\guest.toml)
    #[arg(short, long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Run interactively in the foreground console instead of as a Windows Service
    #[arg(long)]
    console: bool,

    /// Override virtio-serial port path (default: \\.\Global\org.vmsensors.v1)
    #[arg(long, value_name = "PATH")]
    port: Option<String>,

    /// Force-enable HWiNFO64 Custom Sensors registry export
    #[arg(long)]
    hwinfo: bool,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let mut cfg = GuestConfig::load(cli.config.as_deref())?;
    if let Some(port) = cli.port {
        cfg.port_path = port;
    }
    if cli.hwinfo {
        cfg.hwinfo_export = true;
    }
    cfg.validate()?;

    #[cfg(windows)]
    {
        if cli.console {
            win_entry::run_console(&cfg)
        } else {
            win_entry::run_service(cfg)
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (cli.console, cfg);
        anyhow::bail!("vmsensors-win is a Windows-only binary; build and run on Windows 11")
    }
}

#[cfg(windows)]
mod win_entry {
    use std::ffi::OsString;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    use anyhow::Result;
    use tracing::{error, info, warn};
    use vmsensors_protocol::TelemetryFrame;
    use vmsensors_win::config::GuestConfig;
    use vmsensors_win::hwinfo::HwinfoExporter;
    use vmsensors_win::perflib::{PerflibProvider, TelemetryExporter};
    use vmsensors_win::serial::run_reader_loop;
    use windows::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    const SERVICE_NAME: &str = "vmsensors";

    static CONSOLE_STOP: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    static SERVICE_CONFIG: OnceLock<GuestConfig> = OnceLock::new();

    struct CompositeExporter {
        perflib: Option<PerflibProvider>,
        hwinfo: Option<HwinfoExporter>,
        log_frames: bool,
    }

    impl TelemetryExporter for CompositeExporter {
        fn publish(&mut self, frame: &TelemetryFrame) -> Result<()> {
            if let Some(p) = &mut self.perflib {
                if let Err(err) = p.publish(frame) {
                    warn!(error = %err, "Perflib v2 publish failed");
                }
            }
            if let Some(h) = &mut self.hwinfo {
                if let Err(err) = h.publish(frame) {
                    warn!(error = %err, "HWiNFO64 publish failed");
                }
            }
            if self.log_frames {
                info!(
                    ts_ms = frame.ts_ms,
                    cores = frame.cpu_cores.len(),
                    sensors = frame.sensors.len(),
                    pkg_temp_c = ?frame.cpu_package.as_ref().and_then(|p| p.temp_c),
                    pkg_power_w = ?frame.cpu_package.as_ref().and_then(|p| p.power_w),
                    "received telemetry frame"
                );
            }
            Ok(())
        }

        fn clear_stale(&mut self) -> Result<()> {
            if let Some(p) = &mut self.perflib {
                let _ = p.clear_stale();
            }
            if let Some(h) = &mut self.hwinfo {
                let _ = h.clear_stale();
            }
            Ok(())
        }
    }

    unsafe extern "system" fn console_ctrl_handler(
        _ctrl_type: u32,
    ) -> windows::Win32::Foundation::BOOL {
        if let Some(flag) = CONSOLE_STOP.get() {
            flag.store(true, Ordering::Relaxed);
        }
        windows::Win32::Foundation::TRUE
    }

    pub fn run_console(cfg: &GuestConfig) -> Result<()> {
        info!(
            port = %cfg.port_path,
            hwinfo_export = cfg.hwinfo_export,
            "running vmsensors-win in --console mode (Ctrl-C to exit)"
        );

        let stop_flag = Arc::new(AtomicBool::new(false));
        let _ = CONSOLE_STOP.set(Arc::clone(&stop_flag));
        unsafe {
            let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), true);
        }

        let perflib = match PerflibProvider::start() {
            Ok(p) => {
                info!("Perflib v2 provider started");
                Some(p)
            }
            Err(err) => {
                error!(
                    error = %err,
                    "Perflib v2 provider failed to start (run install.ps1 / lodctr first); continuing without Perflib"
                );
                None
            }
        };

        let hwinfo = cfg.hwinfo_export.then(|| {
            info!("HWiNFO64 Custom Sensors registry exporter enabled");
            HwinfoExporter::new(true)
        });

        let mut exporter = CompositeExporter {
            perflib,
            hwinfo,
            log_frames: true,
        };
        run_reader_loop(cfg, &mut exporter, &stop_flag)
    }

    define_windows_service!(ffi_service_main, service_main);

    pub fn run_service(cfg: GuestConfig) -> Result<()> {
        let _ = SERVICE_CONFIG.set(cfg);
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)?;
        Ok(())
    }

    fn service_main(_args: Vec<OsString>) {
        if let Err(err) = run_service_inner() {
            error!(error = %err, "vmsensors service terminated with error");
        }
    }

    fn run_service_inner() -> Result<()> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_for_handler = Arc::clone(&stop_flag);

        let status_handle = service_control_handler::register(
            SERVICE_NAME,
            move |control_event| match control_event {
                ServiceControl::Stop | ServiceControl::Shutdown => {
                    stop_for_handler.store(true, Ordering::Relaxed);
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            },
        )?;

        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::StartPending,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::from_secs(5),
            process_id: None,
        })?;

        let cfg = SERVICE_CONFIG.get().cloned().unwrap_or_default();
        let perflib = PerflibProvider::start()?;
        let hwinfo = cfg.hwinfo_export.then(|| {
            info!("HWiNFO64 Custom Sensors registry exporter enabled");
            HwinfoExporter::new(false)
        });

        let mut exporter = CompositeExporter {
            perflib: Some(perflib),
            hwinfo,
            log_frames: false,
        };

        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Running,
            controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        })?;

        let run_result = run_reader_loop(&cfg, &mut exporter, &stop_flag);

        status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Stopped,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::Win32(u32::from(run_result.is_err())),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        })?;

        run_result
    }
}
