//! Unix domain socket directory watcher and multi-VM frame broadcaster.
//!
//! QEMU binds `/run/vmsensors/<vm>.sock` (`mode="bind"`), while `vmsensors-host`
//! discovers active `*.sock` files, connects as a client, and fans out NDJSON frames.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;
use tracing::{debug, info, warn};

/// Manages client connections to QEMU-bound Unix sockets in `socket_dir`.
pub struct SocketBroadcaster {
    socket_dir: PathBuf,
    write_timeout: Duration,
    peers: HashMap<PathBuf, UnixStream>,
}

impl SocketBroadcaster {
    /// Creates a new broadcaster targeting `socket_dir`.
    #[must_use]
    pub fn new(socket_dir: PathBuf, write_timeout: Duration) -> Self {
        Self {
            socket_dir,
            write_timeout,
            peers: HashMap::new(),
        }
    }

    /// Returns the number of currently connected VM sockets.
    #[must_use]
    pub fn connected_count(&self) -> usize {
        self.peers.len()
    }

    /// Scans `socket_dir` for `*.sock` files, removes vanished sockets, and connects to new ones.
    pub async fn sync_peers(&mut self) {
        let mut discovered = HashSet::new();

        match tokio::fs::read_dir(&self.socket_dir).await {
            Ok(mut entries) => {
                while let Ok(Some(entry)) = entries.next_entry().await {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("sock") {
                        discovered.insert(path);
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                debug!(
                    dir = %self.socket_dir.display(),
                    "socket directory does not exist yet"
                );
            }
            Err(err) => {
                warn!(
                    dir = %self.socket_dir.display(),
                    error = %err,
                    "failed to read socket directory"
                );
                return;
            }
        }

        // Drop peers whose socket file disappeared (e.g. VM stopped).
        self.peers.retain(|path, _| {
            let keep = discovered.contains(path);
            if !keep {
                info!(socket = %path.display(), "VM socket removed; disconnecting");
            }
            keep
        });

        // Connect to any newly discovered socket files.
        for path in discovered {
            if self.peers.contains_key(&path) {
                continue;
            }
            match UnixStream::connect(&path).await {
                Ok(stream) => {
                    info!(socket = %path.display(), "connected to VM socket");
                    self.peers.insert(path, stream);
                }
                Err(err) => {
                    debug!(
                        socket = %path.display(),
                        error = %err,
                        "could not connect to VM socket (will retry)"
                    );
                }
            }
        }
    }

    /// Broadcasts a pre-encoded NDJSON frame to all connected VM sockets.
    ///
    /// Peers that error or exceed `write_timeout` are dropped immediately so a stalled VM
    /// never blocks telemetry delivery to other VMs.
    pub async fn broadcast(&mut self, encoded_frame: &[u8]) -> usize {
        let mut delivered = 0usize;
        let mut failed = Vec::new();

        for (path, stream) in &mut self.peers {
            match tokio::time::timeout(self.write_timeout, stream.write_all(encoded_frame)).await {
                Ok(Ok(())) => {
                    delivered += 1;
                }
                Ok(Err(err)) => {
                    warn!(
                        socket = %path.display(),
                        error = %err,
                        "write failed; dropping VM socket"
                    );
                    failed.push(path.clone());
                }
                Err(_) => {
                    warn!(
                        socket = %path.display(),
                        timeout_ms = self.write_timeout.as_millis(),
                        "write timed out; dropping stalled VM socket"
                    );
                    failed.push(path.clone());
                }
            }
        }

        for path in failed {
            self.peers.remove(&path);
        }

        delivered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::UnixListener;
    use vmsensors_protocol::{decode_frame, encode_frame, TelemetryFrame};

    #[tokio::test]
    async fn fan_out_and_reconnect_across_vm_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let sock_a = dir.path().join("win11-a.sock");
        let sock_b = dir.path().join("win11-b.sock");

        let listener_a = UnixListener::bind(&sock_a).unwrap();
        let listener_b = UnixListener::bind(&sock_b).unwrap();

        let mut broadcaster =
            SocketBroadcaster::new(dir.path().to_path_buf(), Duration::from_millis(250));
        broadcaster.sync_peers().await;
        assert_eq!(broadcaster.connected_count(), 2);

        let (conn_a, _) = listener_a.accept().await.unwrap();
        let (conn_b, _) = listener_b.accept().await.unwrap();

        let frame1 = TelemetryFrame::new(1001);
        let wire1 = encode_frame(&frame1).unwrap();
        let sent = broadcaster.broadcast(wire1.as_bytes()).await;
        assert_eq!(sent, 2);

        let mut reader_a = BufReader::new(conn_a);
        let mut reader_b = BufReader::new(conn_b);
        let mut line_a = String::new();
        let mut line_b = String::new();
        reader_a.read_line(&mut line_a).await.unwrap();
        reader_b.read_line(&mut line_b).await.unwrap();
        assert_eq!(decode_frame(&line_a).unwrap(), frame1);
        assert_eq!(decode_frame(&line_b).unwrap(), frame1);

        // Simulate VM B stopping and removing its socket file.
        drop(reader_b);
        drop(listener_b);
        std::fs::remove_file(&sock_b).unwrap();

        broadcaster.sync_peers().await;
        assert_eq!(broadcaster.connected_count(), 1);

        // Simulate VM B rebooting and re-binding its socket.
        let listener_b2 = UnixListener::bind(&sock_b).unwrap();
        broadcaster.sync_peers().await;
        assert_eq!(broadcaster.connected_count(), 2);
        let (conn_b2, _) = listener_b2.accept().await.unwrap();

        let frame2 = TelemetryFrame::new(2002);
        let wire2 = encode_frame(&frame2).unwrap();
        let sent2 = broadcaster.broadcast(wire2.as_bytes()).await;
        assert_eq!(sent2, 2);

        let mut reader_b2 = BufReader::new(conn_b2);
        let mut line_b2 = String::new();
        reader_b2.read_line(&mut line_b2).await.unwrap();
        assert_eq!(decode_frame(&line_b2).unwrap(), frame2);
    }
}
