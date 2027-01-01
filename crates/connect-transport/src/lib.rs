//! Mutual TLS 1.3 QUIC transport, mDNS discovery, verified QR/nonce pairing, and streaming transfers.

pub mod clipboard_wire;
pub mod discovery;
pub mod dispatch;
pub mod pairing;
pub mod session;
pub mod tls;
pub mod transfer_wire;

pub use dispatch::{IncomingPayload, receive_incoming, receive_incoming_timed};
pub use quinn::Connection;
pub use session::SessionCoordinator;
pub use tls::CongestionProfile;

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

/// Target UDP socket send/receive buffer size (4 MiB, best-effort OS clamping).
/// Eliminates micro-burst packet drops on high-rate LAN / Wi-Fi 6 transfers.
const UDP_SOCKET_BUFFER_BYTES: usize = 4 << 20;

fn bind_udp_socket(bind_addr: SocketAddr) -> Result<std::net::UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let domain = Domain::for_address(bind_addr);
    let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|e| ConnectError::Transport(format!("create UDP socket: {e}")))?;
    // Best-effort: kernels may clamp below 4 MiB (e.g. Android net.core.rmem_max).
    let _ = socket.set_recv_buffer_size(UDP_SOCKET_BUFFER_BYTES);
    let _ = socket.set_send_buffer_size(UDP_SOCKET_BUFFER_BYTES);
    socket
        .set_nonblocking(true)
        .map_err(|e| ConnectError::Transport(format!("UDP nonblocking: {e}")))?;
    socket
        .bind(&bind_addr.into())
        .map_err(|e| ConnectError::Transport(format!("bind UDP socket: {e}")))?;
    Ok(socket.into())
}

impl TransportEndpoint {
    pub fn bind(bind_addr: SocketAddr, identity: Arc<Identity>) -> Result<Self> {
        Self::bind_with_profile(bind_addr, identity, CongestionProfile::default())
    }

    pub fn bind_with_profile(
        bind_addr: SocketAddr,
        identity: Arc<Identity>,
        profile: CongestionProfile,
    ) -> Result<Self> {
        let server_cfg = tls::server_config_with_profile(&identity, profile)?;
        let client_cfg = tls::client_config_with_profile(&identity, profile)?;
        let socket = bind_udp_socket(bind_addr)?;
        let runtime = quinn::default_runtime()
            .ok_or_else(|| ConnectError::Transport("no async runtime available for QUIC".into()))?;
        let mut endpoint = quinn::Endpoint::new(
            quinn::EndpointConfig::default(),
            Some(server_cfg),
            socket,
            runtime,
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
