//! Telemetry frame schema (`v1`) and NDJSON encoding/decoding.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{MAX_FRAME_BYTES, PROTOCOL_VERSION};

/// Errors produced while encoding or decoding `vmsensors` frames.
#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("failed to serialize telemetry frame: {0}")]
    Encode(serde_json::Error),

    #[error("failed to deserialize telemetry frame: {0}")]
    Decode(serde_json::Error),

    #[error("invalid UTF-8 in telemetry frame: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),

    #[error("unsupported protocol version {actual} (expected {expected})")]
    UnsupportedVersion { expected: u32, actual: u32 },

    #[error("telemetry frame exceeds maximum size ({len} bytes > {max} bytes)")]
    FrameTooLarge { len: usize, max: usize },
}

/// Top-level telemetry snapshot streamed from the Linux host to Windows guests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryFrame {
    /// Wire protocol schema version (currently [`PROTOCOL_VERSION`]).
    pub v: u32,
    /// Host Unix timestamp in milliseconds when the frame was collected.
    pub ts_ms: u64,
    /// Aggregate CPU package metrics, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_package: Option<CpuPackage>,
    /// Per-core CPU telemetry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cpu_cores: Vec<CpuCore>,
    /// Generic hardware sensors (NVMe, fans, motherboard temps/voltages/power).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensors: Vec<SensorReading>,
}

impl TelemetryFrame {
    /// Creates an empty [`TelemetryFrame`] stamped with [`PROTOCOL_VERSION`] and `ts_ms`.
    #[must_use]
    pub fn new(ts_ms: u64) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            ts_ms,
            cpu_package: None,
            cpu_cores: Vec::new(),
            sensors: Vec::new(),
        }
    }
}

/// Aggregate CPU package telemetry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuPackage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_pct: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_c: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ppt_w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tdc_a: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edc_a: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soc_power_w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_freq_mhz: Option<u32>,
}

/// Per-core CPU telemetry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuCore {
    pub id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freq_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eff_freq_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_c: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_pct: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voltage_mv: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_mw: Option<u32>,
}

/// Classification of a generic hardware sensor reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorKind {
    StorageTemp,
    FanRpm,
    Temperature,
    VoltageMv,
    PowerW,
}

/// Single hardware sensor reading from `hwmon` or similar host sources.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorReading {
    /// Stable identifier used for Perflib instance tracking (e.g., `"nvme0:composite"`).
    pub id: String,
    /// Driver or chip name (e.g., `"nvme"`, `"nct6775"`).
    pub chip: String,
    /// Human-readable display name shown in PerfMon / HWiNFO64.
    pub label: String,
    /// Sensor category used to route readings to the appropriate counter set.
    pub kind: SensorKind,
    /// Numeric sensor value in canonical units for `kind`.
    pub value: f64,
}

/// Encodes a [`TelemetryFrame`] into a single NDJSON line terminated by `\n`.
pub fn encode_frame(frame: &TelemetryFrame) -> Result<String, ProtocolError> {
    let mut encoded = serde_json::to_string(frame).map_err(ProtocolError::Encode)?;
    encoded.push('\n');

    if encoded.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            len: encoded.len(),
            max: MAX_FRAME_BYTES,
        });
    }

    Ok(encoded)
}

/// Decodes a single NDJSON line (with or without trailing `\r\n`) into a [`TelemetryFrame`].
pub fn decode_frame(line: &str) -> Result<TelemetryFrame, ProtocolError> {
    if line.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            len: line.len(),
            max: MAX_FRAME_BYTES,
        });
    }

    let trimmed = line.trim_end_matches(['\r', '\n']);
    let frame: TelemetryFrame = serde_json::from_str(trimmed).map_err(ProtocolError::Decode)?;

    if frame.v != PROTOCOL_VERSION {
        return Err(ProtocolError::UnsupportedVersion {
            expected: PROTOCOL_VERSION,
            actual: frame.v,
        });
    }

    Ok(frame)
}

/// Streaming NDJSON decoder with bounded buffering and automatic line-level resynchronization.
///
/// Designed for raw byte streams such as `virtio-serial`, where reconnects or VM reboots
/// may deliver truncated leading fragments before the next `\n`.
#[derive(Debug)]
pub struct FrameDecoder {
    buf: Vec<u8>,
    max_frame_bytes: usize,
    discarding_oversized: bool,
    oversized_bytes: usize,
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameDecoder {
    /// Creates a decoder using the default [`MAX_FRAME_BYTES`] limit.
    #[must_use]
    pub fn new() -> Self {
        Self::with_max_frame_bytes(MAX_FRAME_BYTES)
    }

    /// Creates a decoder with a custom maximum frame size in bytes.
    #[must_use]
    pub fn with_max_frame_bytes(max_frame_bytes: usize) -> Self {
        Self {
            buf: Vec::new(),
            max_frame_bytes,
            discarding_oversized: false,
            oversized_bytes: 0,
        }
    }

    /// Appends raw bytes from the transport and returns all completed frame results.
    ///
    /// Blank lines are silently ignored. Malformed or oversized lines produce an `Err`
    /// item while leaving the decoder synchronized for subsequent frames.
    pub fn push(&mut self, mut chunk: &[u8]) -> Vec<Result<TelemetryFrame, ProtocolError>> {
        let mut results = Vec::new();

        while !chunk.is_empty() {
            if self.discarding_oversized {
                if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                    self.oversized_bytes += pos + 1;
                    results.push(Err(ProtocolError::FrameTooLarge {
                        len: self.oversized_bytes,
                        max: self.max_frame_bytes,
                    }));
                    self.discarding_oversized = false;
                    self.oversized_bytes = 0;
                    chunk = &chunk[pos + 1..];
                } else {
                    self.oversized_bytes += chunk.len();
                    break;
                }
                continue;
            }

            if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                let line_part = &chunk[..=pos];
                let total_len = self.buf.len() + line_part.len();

                if total_len > self.max_frame_bytes {
                    self.buf.clear();
                    results.push(Err(ProtocolError::FrameTooLarge {
                        len: total_len,
                        max: self.max_frame_bytes,
                    }));
                } else {
                    self.buf.extend_from_slice(line_part);
                    let line_bytes = std::mem::take(&mut self.buf);
                    if let Some(res) = decode_line_bytes(&line_bytes, self.max_frame_bytes) {
                        results.push(res);
                    }
                }

                chunk = &chunk[pos + 1..];
            } else {
                let projected_len = self.buf.len() + chunk.len();
                if projected_len > self.max_frame_bytes {
                    self.buf.clear();
                    self.discarding_oversized = true;
                    self.oversized_bytes = projected_len;
                } else {
                    self.buf.extend_from_slice(chunk);
                }
                break;
            }
        }

        results
    }

    /// Clears any buffered partial frame state (e.g., on transport reconnect).
    pub fn reset(&mut self) {
        self.buf.clear();
        self.discarding_oversized = false;
        self.oversized_bytes = 0;
    }

    /// Returns the number of currently buffered bytes awaiting a newline.
    #[must_use]
    pub fn buffered_len(&self) -> usize {
        self.buf.len()
    }
}

fn decode_line_bytes(
    bytes: &[u8],
    max_frame_bytes: usize,
) -> Option<Result<TelemetryFrame, ProtocolError>> {
    if bytes.len() > max_frame_bytes {
        return Some(Err(ProtocolError::FrameTooLarge {
            len: bytes.len(),
            max: max_frame_bytes,
        }));
    }

    let line = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(err) => return Some(Err(ProtocolError::InvalidUtf8(err))),
    };

    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    Some(decode_frame(trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frame() -> TelemetryFrame {
        TelemetryFrame {
            v: PROTOCOL_VERSION,
            ts_ms: 1_733_960_000_000,
            cpu_package: Some(CpuPackage {
                load_pct: Some(18.4),
                temp_c: Some(54.2),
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
                    value: 41.0,
                },
                SensorReading {
                    id: "nct6775:fan1".into(),
                    chip: "nct6775".into(),
                    label: "CPU Fan".into(),
                    kind: SensorKind::FanRpm,
                    value: 1120.0,
                },
                SensorReading {
                    id: "nct6775:temp2".into(),
                    chip: "nct6775".into(),
                    label: "Motherboard".into(),
                    kind: SensorKind::Temperature,
                    value: 34.5,
                },
                SensorReading {
                    id: "nct6775:in0".into(),
                    chip: "nct6775".into(),
                    label: "Vcore".into(),
                    kind: SensorKind::VoltageMv,
                    value: 1240.0,
                },
            ],
        }
    }

    #[test]
    fn round_trip_full_frame() {
        let frame = sample_frame();
        let encoded = encode_frame(&frame).expect("encode should succeed");

        assert!(encoded.ends_with('\n'));
        assert_eq!(encoded.matches('\n').count(), 1);

        let decoded = decode_frame(&encoded).expect("decode should succeed");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn graceful_degradation_omits_none_fields() {
        let mut frame = TelemetryFrame::new(1_733_960_000_500);
        frame.cpu_cores.push(CpuCore {
            id: 3,
            freq_mhz: Some(3600),
            load_pct: Some(12.5),
            ..Default::default()
        });

        let encoded = encode_frame(&frame).expect("encode should succeed");
        assert!(!encoded.contains("cpu_package"));
        assert!(!encoded.contains("eff_freq_mhz"));
        assert!(!encoded.contains("temp_c"));
        assert!(!encoded.contains("sensors"));

        let decoded = decode_frame(&encoded).expect("decode should succeed");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn rejects_unsupported_protocol_version() {
        let json = r#"{"v":2,"ts_ms":100}"#;
        let err = decode_frame(json).expect_err("version 2 must be rejected");
        assert!(matches!(
            err,
            ProtocolError::UnsupportedVersion {
                expected: 1,
                actual: 2
            }
        ));
    }

    #[test]
    fn ignores_unknown_fields_for_forward_compat() {
        let json =
            r#"{"v":1,"ts_ms":100,"future_field":true,"cpu_package":{"temp_c":45.0,"extra":1}}"#;
        let frame = decode_frame(json).expect("unknown fields should be ignored");
        assert_eq!(frame.ts_ms, 100);
        assert_eq!(frame.cpu_package.unwrap().temp_c, Some(45.0));
    }

    #[test]
    fn decoder_handles_chunked_and_batched_frames() {
        let f1 = sample_frame();
        let mut f2 = TelemetryFrame::new(1_733_960_001_000);
        f2.sensors.push(SensorReading {
            id: "amdgpu:power1".into(),
            chip: "amdgpu".into(),
            label: "PPT".into(),
            kind: SensorKind::PowerW,
            value: 25.5,
        });

        let mut stream = encode_frame(&f1).unwrap();
        stream.push_str("\r\n");
        stream.push_str(&encode_frame(&f2).unwrap());

        let bytes = stream.as_bytes();
        let mut decoder = FrameDecoder::new();

        // Feed in small chunks to exercise cross-boundary assembly.
        let mut frames = Vec::new();
        for chunk in bytes.chunks(17) {
            for res in decoder.push(chunk) {
                frames.push(res.expect("valid frame expected"));
            }
        }

        assert_eq!(frames, vec![f1, f2]);
        assert_eq!(decoder.buffered_len(), 0);
    }

    #[test]
    fn decoder_resyncs_after_partial_or_corrupt_line() {
        let valid = sample_frame();
        let valid_line = encode_frame(&valid).unwrap();

        let mut raw = Vec::new();
        // Simulated mid-frame garbage after VM reconnect.
        raw.extend_from_slice(b"\"temp_c\":51.8}]}\n");
        // Invalid UTF-8 line.
        raw.extend_from_slice(&[0xff, 0xfe, b'\n']);
        // Followed by a valid frame.
        raw.extend_from_slice(valid_line.as_bytes());

        let mut decoder = FrameDecoder::new();
        let results = decoder.push(&raw);

        assert_eq!(results.len(), 3);
        assert!(matches!(results[0], Err(ProtocolError::Decode(_))));
        assert!(matches!(results[1], Err(ProtocolError::InvalidUtf8(_))));
        assert_eq!(results[2].as_ref().unwrap(), &valid);
    }

    #[test]
    fn decoder_rejects_oversized_line_and_recovers() {
        let valid = TelemetryFrame::new(42);
        let valid_line = encode_frame(&valid).unwrap();

        let mut decoder = FrameDecoder::with_max_frame_bytes(64);
        let mut results = Vec::new();

        // Oversized line split across two chunks without newline until the end.
        results.extend(decoder.push(&[b'x'; 50]));
        results.extend(decoder.push(&[b'x'; 50]));
        results.extend(decoder.push(b"\n"));
        // Next valid frame must succeed cleanly.
        results.extend(decoder.push(valid_line.as_bytes()));

        assert_eq!(results.len(), 2);
        assert!(matches!(
            results[0],
            Err(ProtocolError::FrameTooLarge { len: 101, max: 64 })
        ));
        assert_eq!(results[1].as_ref().unwrap(), &valid);
        assert_eq!(decoder.buffered_len(), 0);
    }
}
