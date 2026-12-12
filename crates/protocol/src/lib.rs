//! Shared wire protocol types and NDJSON framing for `vmsensors`.
//!
//! Each telemetry snapshot is transmitted over `virtio-serial`
//! (`org.vmsensors.v1`) as a single UTF-8 JSON line terminated by `\n`.

pub mod frame;

pub use frame::{
    decode_frame, encode_frame, CpuCore, CpuPackage, FrameDecoder, ProtocolError, SensorKind,
    SensorReading, TelemetryFrame,
};

/// Current wire protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// Default virtio-serial port name configured in libvirt/QEMU and opened by the guest.
pub const VIRTIO_PORT_NAME: &str = "org.vmsensors.v1";

/// Maximum allowed size of a single NDJSON frame in bytes (including trailing newline).
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
