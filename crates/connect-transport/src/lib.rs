//! Mutual TLS 1.3 QUIC transport, mDNS discovery, verified QR/nonce pairing, and streaming transfers.

pub mod clipboard_wire;
pub mod discovery;
pub mod dispatch;
pub mod pairing;
pub mod session;
pub mod tls;
pub mod transfer_wire;

pub use dispatch::{IncomingPayload, receive_incoming};
pub use quinn::Connection;
pub use session::SessionCoordinator;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use connect_core::{ConnectError, Fingerprint, Result};
use connect_identity::Identity;

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

/// Owns a QUIC endpoint bound for mutual TLS 1.3 (`easyconnect/1`).
pub struct TransportEndpoint {
    endpoint: quinn::Endpoint,
    identity: Arc<Identity>,
}

impl TransportEndpoint {
    pub fn bind(bind_addr: SocketAddr, identity: Arc<Identity>) -> Result<Self> {
        let server_cfg = tls::server_config(&identity)?;
        let client_cfg = tls::client_config(&identity)?;
        // Absorb short scheduling stalls without dropping bursts in the OS UDP queue.
        // Android may cap these requests. Keep its defaults if it refuses either one.
        let socket = std::net::UdpSocket::bind(bind_addr)?;
        let opts = socket2::SockRef::from(&socket);
        let _ = opts.set_recv_buffer_size(4 << 20);
        let _ = opts.set_send_buffer_size(2 << 20);
        let mut endpoint = quinn::Endpoint::new(
            Default::default(),
            Some(server_cfg),
            socket,
            Arc::new(quinn::TokioRuntime),
        )
        .map_err(|e| ConnectError::Transport(format!("bind QUIC endpoint: {e}")))?;
        endpoint.set_default_client_config(client_cfg);
        Ok(Self { endpoint, identity })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        self.endpoint
            .local_addr()
            .map_err(|e| ConnectError::Transport(format!("local_addr: {e}")))
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Connect to a remote EasyConnect peer and return the verified mTLS connection and its fingerprint.
    pub async fn connect(
        &self,
        addr: SocketAddr,
        expected_fp: Option<&Fingerprint>,
    ) -> Result<(quinn::Connection, Fingerprint)> {
        let connecting = self
            .endpoint
            .connect(addr, "easyconnect.local")
            .map_err(|e| ConnectError::Transport(format!("connect init: {e}")))?;
        let conn = tokio::time::timeout(DEFAULT_CONNECT_TIMEOUT, connecting)
            .await
            .map_err(|_| ConnectError::Transport("connect timed out".into()))?
            .map_err(|e| ConnectError::Transport(format!("connect handshake: {e}")))?;
        let peer_fp = tls::peer_fingerprint(&conn)?;
        if let Some(expected) = expected_fp
            && &peer_fp != expected
        {
            conn.close(1u32.into(), b"fingerprint mismatch");
            return Err(ConnectError::KeyMismatch {
                device_id: expected.device_id().to_string(),
            });
        }
        Ok((conn, peer_fp))
    }

    /// Try alternate routes only before submitting an offer. An ambiguous final
    /// acknowledgement must never result in a second copy on the receiver.
    pub async fn connect_preferred(
        &self,
        mut addresses: Vec<SocketAddr>,
        fingerprint: &Fingerprint,
    ) -> Result<quinn::Connection> {
        addresses.retain(|a| {
            a.is_ipv4() && !a.ip().is_unspecified() && !a.ip().is_multicast() && a.port() != 0
        });
        let mut seen = std::collections::HashSet::new();
        addresses.retain(|a| seen.insert(*a));
        #[cfg(windows)]
        addresses.sort_by_cached_key(|a| std::cmp::Reverse(link_bps(*a)));
        addresses.truncate(5);
        let mut last =
            ConnectError::Transport("No usable peer address. Check the local network.".into());
        let count = addresses.len();
        for (i, address) in addresses.into_iter().enumerate() {
            let attempt = self.connect(address, Some(fingerprint));
            let result = if i + 1 == count {
                attempt.await
            } else {
                match tokio::time::timeout(Duration::from_millis(900), attempt).await {
                    Ok(result) => result,
                    Err(_) => continue,
                }
            };
            match result {
                Ok((conn, _)) => return Ok(conn),
                Err(err) => last = err,
            }
        }
        Err(last)
    }

    /// Accept the next incoming QUIC connection and extract the peer's verified certificate fingerprint.
    pub async fn accept(&self) -> Option<Result<(quinn::Connection, Fingerprint)>> {
        let incoming = self.endpoint.accept().await?;
        let conn = match incoming.await {
            Ok(c) => c,
            Err(e) => {
                return Some(Err(ConnectError::Transport(format!(
                    "accept handshake: {e}"
                ))));
            }
        };
        Some(tls::peer_fingerprint(&conn).map(|fp| (conn, fp)))
    }

    pub fn close(&self) {
        self.endpoint.close(0u32.into(), b"stopped");
    }

    /// Wait briefly for in-flight packets to be acknowledged before shutting down.
    pub async fn wait_idle(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(2), self.endpoint.wait_idle()).await;
    }
}

/// The adapter rate is a route hint, not measured application throughput.
#[cfg(windows)]
pub fn link_bps(address: SocketAddr) -> u64 {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetBestInterface, GetIfEntry2, MIB_IF_ROW2,
    };
    let std::net::IpAddr::V4(ip) = address.ip() else {
        return 0;
    };
    let mut row = MIB_IF_ROW2::default();
    // SAFETY: both API calls write into live, initialized fields of the local row.
    unsafe {
        if GetBestInterface(u32::from_ne_bytes(ip.octets()), &mut row.InterfaceIndex) != 0
            || GetIfEntry2(&mut row) != 0
            || row.OperStatus != 1
            || row.TransmitLinkSpeed == u64::MAX
        {
            return 0;
        }
    }
    row.TransmitLinkSpeed
}
