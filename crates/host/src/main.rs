//! `vmsensors-host` — Linux hypervisor telemetry daemon.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use clap::Parser;
use tracing::{debug, info, warn};
use vmsensors_host::collectors::cpufreq::CpuFreqCollector;
use vmsensors_host::collectors::hwmon::HwmonCollector;
use vmsensors_host::collectors::proc_stat::ProcStatCollector;
use vmsensors_host::collectors::zensmu::ZensmuCollector;
use vmsensors_host::collectors::Collector;
use vmsensors_host::config::HostConfig;
use vmsensors_host::transport::SocketBroadcaster;
use vmsensors_protocol::{encode_frame, TelemetryFrame};

#[derive(Debug, Parser)]
#[command(
    name = "vmsensors-host",
    version,
    about = "Stream Linux hypervisor hardware telemetry to Windows guests over virtio-serial"
)]
struct Cli {
    /// Path to TOML configuration file (defaults to /etc/vmsensors/host.toml if present)
    #[arg(short, long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Collect a single snapshot, print JSON to stdout, and exit
    #[arg(long)]
    once: bool,

    /// Pretty-print JSON when combined with --once
    #[arg(long)]
    pretty: bool,

    /// Override the directory watched for QEMU-bound *.sock files
    #[arg(long, value_name = "DIR")]
    socket_dir: Option<PathBuf>,

    /// Override telemetry polling interval in milliseconds
    #[arg(long, value_name = "MS")]
    interval_ms: Option<u64>,
}

fn build_collectors(cfg: &HostConfig) -> Vec<Box<dyn Collector>> {
    let mut collectors: Vec<Box<dyn Collector>> = vec![Box::new(ProcStatCollector::new())];

    if cfg.cpufreq.enabled {
        collectors.push(Box::new(CpuFreqCollector::new(&cfg.cpufreq)));
    } else {
        info!("cpufreq collector disabled by config");
    }

    collectors.push(Box::new(HwmonCollector::new(cfg.hwmon.clone())));

    if let Some(zensmu) = ZensmuCollector::from_config(&cfg.zensmu) {
        info!(binary = %cfg.zensmu.binary, "zensmu collector enabled");
        collectors.push(Box::new(zensmu));
    } else {
        info!("zensmu collector disabled or binary not found on PATH");
    }

    collectors
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn collect_frame(collectors: &mut [Box<dyn Collector>]) -> TelemetryFrame {
    let mut frame = TelemetryFrame::new(now_unix_ms());
    for collector in collectors {
        if let Err(err) = collector.collect(&mut frame) {
            debug!(collector = collector.name(), error = %err, "collector failed");
        }
    }
    frame
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let mut cfg = HostConfig::load(cli.config.as_deref())?;

    if let Some(dir) = cli.socket_dir {
        cfg.socket_dir = dir;
    }
    if let Some(ms) = cli.interval_ms {
        cfg.interval_ms = ms;
    }
    cfg.validate()?;

    let mut collectors = build_collectors(&cfg);

    if cli.once {
        // Prime /proc/stat baseline briefly so --once can emit CPU utilization too.
        let _ = collect_frame(&mut collectors);
        tokio::time::sleep(Duration::from_millis(150)).await;
        let frame = collect_frame(&mut collectors);

        if cli.pretty {
            println!("{}", serde_json::to_string_pretty(&frame)?);
        } else {
            print!("{}", encode_frame(&frame)?);
        }
        return Ok(());
    }

    info!(
        socket_dir = %cfg.socket_dir.display(),
        interval_ms = cfg.interval_ms,
        "starting vmsensors-host daemon"
    );

    let mut broadcaster = SocketBroadcaster::new(
        cfg.socket_dir.clone(),
        Duration::from_millis(cfg.write_timeout_ms),
    );
    broadcaster.sync_peers().await;

    let mut poll_tick = tokio::time::interval(Duration::from_millis(cfg.interval_ms));
    let mut scan_tick = tokio::time::interval(Duration::from_millis(cfg.socket_scan_ms));
    poll_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    scan_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = poll_tick.tick() => {
                if broadcaster.connected_count() == 0 {
                    continue;
                }
                let frame = collect_frame(&mut collectors);
                match encode_frame(&frame) {
                    Ok(encoded) => {
                        let delivered = broadcaster.broadcast(encoded.as_bytes()).await;
                        debug!(delivered, "broadcast telemetry frame");
                    }
                    Err(err) => {
                        warn!(error = %err, "failed to encode telemetry frame");
                    }
                }
            }
            _ = scan_tick.tick() => {
                broadcaster.sync_peers().await;
            }
            _ = shutdown_signal() => {
                info!("shutdown signal received; exiting");
                break;
            }
        }
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}
