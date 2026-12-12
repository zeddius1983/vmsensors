//! Virtio-serial (`\\.\Global\org.vmsensors.v1`) reader with reconnect backoff and staleness zeroing.

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use anyhow::{bail, Result};
    use tracing::{debug, info, warn};
    use vmsensors_protocol::FrameDecoder;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_IO_PENDING, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

    use crate::config::GuestConfig;
    use crate::mapping::{next_backoff, StalenessTracker};
    use crate::perflib::TelemetryExporter;

    const READ_BUF_SIZE: usize = 8192;
    const POLL_SLICE_MS: u32 = 250;

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() && self.0 != HANDLE::default() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    /// Runs the blocking virtio-serial read/reconnect loop until `stop_flag` is set.
    pub fn run_reader_loop(
        cfg: &GuestConfig,
        exporter: &mut dyn TelemetryExporter,
        stop_flag: &Arc<AtomicBool>,
    ) -> Result<()> {
        let mut backoff = cfg.reconnect_min_duration();
        let max_backoff = cfg.reconnect_max_duration();
        let mut staleness = StalenessTracker::new(cfg.staleness_duration());
        let mut decoder = FrameDecoder::new();

        while !stop_flag.load(Ordering::Relaxed) {
            match open_virtio_port(&cfg.port_path) {
                Ok(port) => {
                    info!(port = %cfg.port_path, "opened virtio-serial port");
                    backoff = cfg.reconnect_min_duration();
                    decoder.reset();

                    if let Err(err) = read_until_disconnect(
                        &port,
                        &mut decoder,
                        &mut staleness,
                        exporter,
                        stop_flag,
                    ) {
                        if !stop_flag.load(Ordering::Relaxed) {
                            warn!(error = %err, "virtio-serial stream disconnected");
                        }
                    }
                }
                Err(err) => {
                    debug!(
                        port = %cfg.port_path,
                        error = %err,
                        retry_ms = backoff.as_millis(),
                        "could not open virtio-serial port; backing off"
                    );
                }
            }

            if staleness.check_transition_to_stale(Instant::now()) {
                warn!("telemetry stream stale; clearing active counters");
                let _ = exporter.clear_stale();
            }

            sleep_interruptible(backoff, stop_flag, &mut staleness, exporter);
            backoff = next_backoff(backoff, max_backoff);
        }

        let _ = exporter.clear_stale();
        Ok(())
    }

    fn open_virtio_port(port_path: &str) -> Result<OwnedHandle> {
        let wide: Vec<u16> = port_path.encode_utf16().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(FILE_FLAG_OVERLAPPED.0),
                HANDLE::default(),
            )?
        };
        if handle == INVALID_HANDLE_VALUE {
            bail!("CreateFileW returned INVALID_HANDLE_VALUE");
        }
        Ok(OwnedHandle(handle))
    }

    fn read_until_disconnect(
        port: &OwnedHandle,
        decoder: &mut FrameDecoder,
        staleness: &mut StalenessTracker,
        exporter: &mut dyn TelemetryExporter,
        stop_flag: &Arc<AtomicBool>,
    ) -> Result<()> {
        let event = OwnedHandle(unsafe { CreateEventW(None, true, false, PCWSTR::null())? });
        let mut buf = [0u8; READ_BUF_SIZE];

        while !stop_flag.load(Ordering::Relaxed) {
            unsafe {
                let _ = ResetEvent(event.0);
            }
            let mut overlapped = OVERLAPPED {
                hEvent: event.0,
                ..Default::default()
            };

            let mut bytes_read: u32 = 0;
            let read_res = unsafe {
                ReadFile(
                    port.0,
                    Some(&mut buf),
                    Some(&mut bytes_read),
                    Some(&mut overlapped),
                )
            };

            if let Err(err) = read_res {
                let last_err = unsafe { GetLastError() };
                if last_err != ERROR_IO_PENDING {
                    return Err(err.into());
                }

                // Wait in short slices so stop_flag and staleness watchdog stay responsive.
                loop {
                    let wait = unsafe { WaitForSingleObject(event.0, POLL_SLICE_MS) };
                    if wait == WAIT_OBJECT_0 {
                        unsafe {
                            GetOverlappedResult(port.0, &overlapped, &mut bytes_read, false)?;
                        }
                        break;
                    } else if wait == WAIT_TIMEOUT {
                        if staleness.check_transition_to_stale(Instant::now()) {
                            warn!("no valid telemetry frame within staleness window; clearing counters");
                            let _ = exporter.clear_stale();
                        }
                        if stop_flag.load(Ordering::Relaxed) {
                            cancel_and_wait(port.0, &overlapped);
                            return Ok(());
                        }
                    } else {
                        cancel_and_wait(port.0, &overlapped);
                        bail!("WaitForSingleObject failed with status {}", wait.0);
                    }
                }
            }

            if bytes_read == 0 {
                bail!("EOF on virtio-serial port");
            }

            for frame_res in decoder.push(&buf[..bytes_read as usize]) {
                match frame_res {
                    Ok(frame) => {
                        staleness.mark_fresh(Instant::now());
                        if let Err(err) = exporter.publish(&frame) {
                            warn!(error = %err, "failed to publish telemetry frame");
                        }
                    }
                    Err(err) => {
                        debug!(error = %err, "discarded malformed frame while resynchronizing");
                    }
                }
            }

            // Check staleness on every read iteration so continuous malformed or
            // unsupported-version traffic cannot keep previous counters alive.
            if staleness.check_transition_to_stale(Instant::now()) {
                warn!("no valid telemetry frame within staleness window; clearing counters");
                let _ = exporter.clear_stale();
            }
        }

        Ok(())
    }

    /// Cancels a pending overlapped I/O request and waits for completion so the caller's
    /// stack-allocated `OVERLAPPED` and read buffer remain valid until the driver finishes.
    fn cancel_and_wait(port: HANDLE, overlapped: &OVERLAPPED) {
        let mut transferred: u32 = 0;
        unsafe {
            let _ = CancelIoEx(port, Some(overlapped));
            let _ = GetOverlappedResult(port, overlapped, &mut transferred, true);
        }
    }

    fn sleep_interruptible(
        total: Duration,
        stop_flag: &Arc<AtomicBool>,
        staleness: &mut StalenessTracker,
        exporter: &mut dyn TelemetryExporter,
    ) {
        let deadline = Instant::now() + total;
        while !stop_flag.load(Ordering::Relaxed) {
            let now = Instant::now();
            if staleness.check_transition_to_stale(now) {
                warn!("telemetry stream stale during reconnect backoff; clearing counters");
                let _ = exporter.clear_stale();
            }
            if now >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            std::thread::sleep(remaining.min(Duration::from_millis(100)));
        }
    }
}

#[cfg(windows)]
pub use imp::run_reader_loop;
