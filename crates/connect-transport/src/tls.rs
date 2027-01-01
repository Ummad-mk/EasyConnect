//! Mutual TLS 1.3 configuration and RFC 5705 pairing code exporter for `easyconnect/1`.

use std::sync::Arc;
use std::time::Duration;

use connect_core::{ConnectError, Fingerprint, Result};
use connect_identity::{Identity, cert_fingerprint, format_pairing_code};
use connect_protocol::ALPN;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};

#[allow(deprecated, reason = "Quinn 0.11 uses the ring rustls backend.")]
fn crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Accepts self-signed X.509 certificates while STILL verifying real TLS 1.3 handshake signatures.
/// Certificate trust is enforced strictly above TLS by comparing SHA-256 fingerprints against
/// the pinned trust store or an authenticated QR pairing invite.
#[derive(Debug)]
struct PinnedFingerprintVerifier(WebPkiSupportedAlgorithms);

impl PinnedFingerprintVerifier {
    fn new() -> Self {
        Self(crypto_provider().signature_verification_algorithms)
    }
}

impl ServerCertVerifier for PinnedFingerprintVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is disallowed".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

impl ClientCertVerifier for PinnedFingerprintVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is disallowed".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }
}

/// Congestion-control profile used for QUIC benchmarking and transport tuning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CongestionProfile {
    /// BBR with a 256 KiB initial window (production default for LAN/hotspot bursts).
    #[default]
    Bbr,
    /// Quinn default congestion controller (CUBIC, default initial window).
    Cubic,
}

fn transport_config(profile: CongestionProfile) -> Arc<quinn::TransportConfig> {
    let mut cfg = quinn::TransportConfig::default();
    match profile {
        CongestionProfile::Bbr => {
            // Use BBR with a LAN-sized initial window so short/medium videos skip slow-start ramp.
            let mut bbr = quinn::congestion::BbrConfig::default();
            bbr.initial_window(256 * 1024);
            cfg.congestion_controller_factory(Arc::new(bbr));
        }
        CongestionProfile::Cubic => {
            cfg.congestion_controller_factory(Arc::new(quinn::congestion::CubicConfig::default()));
        }
    }
    cfg.stream_receive_window(quinn::VarInt::from_u32(16 << 20));
    cfg.receive_window(quinn::VarInt::from_u32(64 << 20));
    cfg.send_window(64 << 20);
    cfg.max_concurrent_uni_streams(quinn::VarInt::from_u32(16));
    cfg.keep_alive_interval(Some(Duration::from_secs(5)));
    cfg.max_idle_timeout(Some(quinn::VarInt::from_u32(30_000).into()));
    Arc::new(cfg)
}

pub fn server_config(me: &Identity) -> Result<quinn::ServerConfig> {
    server_config_with_profile(me, CongestionProfile::default())
}

pub fn server_config_with_profile(
    me: &Identity,
    profile: CongestionProfile,
) -> Result<quinn::ServerConfig> {
    let mut tls = rustls::ServerConfig::builder_with_provider(crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| ConnectError::Transport(format!("TLS server version: {e}")))?
        .with_client_cert_verifier(Arc::new(PinnedFingerprintVerifier::new()))
        .with_single_cert(vec![me.cert.clone()], me.private_key())
        .map_err(|e| ConnectError::Transport(format!("TLS server cert: {e}")))?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let quic_crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls)
        .map_err(|e| ConnectError::Transport(format!("QUIC server crypto: {e}")))?;
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(quic_crypto));
    cfg.transport_config(transport_config(profile));
    Ok(cfg)
}

pub fn client_config(me: &Identity) -> Result<quinn::ClientConfig> {
    client_config_with_profile(me, CongestionProfile::default())
}

pub fn client_config_with_profile(
    me: &Identity,
    profile: CongestionProfile,
) -> Result<quinn::ClientConfig> {
    let mut tls = rustls::ClientConfig::builder_with_provider(crypto_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| ConnectError::Transport(format!("TLS client version: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedFingerprintVerifier::new()))
        .with_client_auth_cert(vec![me.cert.clone()], me.private_key())
        .map_err(|e| ConnectError::Transport(format!("TLS client cert: {e}")))?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
        .map_err(|e| ConnectError::Transport(format!("QUIC client crypto: {e}")))?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(quic_crypto));
    cfg.transport_config(transport_config(profile));
    Ok(cfg)
}

/// Extract the verified SHA-256 certificate fingerprint presented by the peer.
pub fn peer_fingerprint(conn: &quinn::Connection) -> Result<Fingerprint> {
    let any = conn
        .peer_identity()
        .ok_or_else(|| ConnectError::Transport("peer presented no TLS identity".into()))?;
    let certs = any
        .downcast::<Vec<CertificateDer<'static>>>()
        .map_err(|_| ConnectError::Transport("unexpected peer identity type".into()))?;
    let leaf = certs
        .first()
        .ok_or_else(|| ConnectError::Transport("peer presented empty cert chain".into()))?;
    cert_fingerprint(leaf)
}

/// Derive a 6-digit pairing verification code bound to the TLS 1.3 session, invite ID,
/// nonce, and both peer certificate fingerprints (RFC 5705 exporter).
pub fn pairing_code(
    conn: &quinn::Connection,
    invite_id: &str,
    nonce: &str,
    initiator_fp: &Fingerprint,
    responder_fp: &Fingerprint,
) -> Result<String> {
    let transcript = format!("{invite_id}:{nonce}:{initiator_fp}:{responder_fp}");
    let context_digest = ring::digest::digest(&ring::digest::SHA256, transcript.as_bytes());
    let mut out = [0u8; 8];
    conn.export_keying_material(&mut out, b"easyconnect pairing v1", context_digest.as_ref())
        .map_err(|_| ConnectError::Pairing("TLS keying material export failed".into()))?;
    Ok(format_pairing_code(&out))
}
