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
        let mut endpoint = quinn::Endpoint::server(server_cfg, bind_addr)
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
