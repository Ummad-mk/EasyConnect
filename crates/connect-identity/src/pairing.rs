//! Time-limited, single-use pairing invitations (for QR codes) and replay protection.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use connect_core::{ConnectError, Fingerprint, Result};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

/// Default invite lifetime in seconds (2 minutes).
pub const DEFAULT_INVITE_TTL_SECS: i64 = 120;

/// Pairing invite payload encoded into a QR code.
/// Contains NO private key material.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInvite {
    pub version: u32,
    pub invite_id: String,
    /// 256-bit random single-use nonce (lowercase hex).
    pub nonce: String,
    pub fingerprint: Fingerprint,
    pub endpoint: SocketAddr,
    pub device_name: String,
    pub expires_at_unix: i64,
}

impl PairingInvite {
    pub fn generate(
        fingerprint: Fingerprint,
        endpoint: SocketAddr,
        device_name: String,
        ttl_secs: i64,
    ) -> Result<Self> {
        let rng = SystemRandom::new();
        let mut id_bytes = [0u8; 16];
        let mut nonce_bytes = [0u8; 32];
        rng.fill(&mut id_bytes)
            .map_err(|_| ConnectError::Pairing("failed to generate invite id".into()))?;
        rng.fill(&mut nonce_bytes)
            .map_err(|_| ConnectError::Pairing("failed to generate invite nonce".into()))?;

        let now = now_unix();
        Ok(Self {
            version: 1,
            invite_id: hex_encode(&id_bytes),
            nonce: hex_encode(&nonce_bytes),
            fingerprint,
            endpoint,
            device_name,
            expires_at_unix: now.saturating_add(ttl_secs.max(15)),
        })
    }

    pub fn is_expired(&self, now_unix: i64) -> bool {
        now_unix > self.expires_at_unix
    }

    pub fn to_qr_json(&self) -> Result<String> {
        serde_json::to_string(self)
            .map_err(|e| ConnectError::Pairing(format!("serialize invite: {e}")))
    }

    pub fn from_qr_json(raw: &str) -> Result<Self> {
        if raw.len() > 4096 {
            return Err(ConnectError::Pairing("QR payload too large".into()));
        }
        let invite: Self = serde_json::from_str(raw)
            .map_err(|e| ConnectError::Pairing(format!("invalid QR invite: {e}")))?;
        if invite.version != 1 {
            return Err(ConnectError::Pairing(format!(
                "unsupported invite version {}",
                invite.version
            )));
        }
        if invite.invite_id.len() != 32 || !invite.invite_id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ConnectError::Pairing("invalid invite id".into()));
        }
        if invite.nonce.len() != 64 || !invite.nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ConnectError::Pairing("invalid invite nonce".into()));
        }
        Ok(invite)
    }
}

/// Tracks active and consumed invites to prevent replay attacks.
#[derive(Default)]
pub struct InviteRegistry {
    active: HashMap<String, PairingInvite>,
    consumed: HashSet<String>,
}

impl InviteRegistry {
    pub fn register(&mut self, invite: PairingInvite) {
        self.prune(now_unix());
        self.active.insert(invite.invite_id.clone(), invite);
    }

    /// Validate and atomically consume an invite matching `(invite_id, nonce)`.
    pub fn verify_and_consume(&mut self, invite_id: &str, nonce: &str) -> Result<PairingInvite> {
        let now = now_unix();
        if self.consumed.contains(invite_id) {
            return Err(ConnectError::InviteReplayed);
        }
        let Some(invite) = self.active.get(invite_id) else {
            return Err(ConnectError::Pairing("unknown or expired invite".into()));
        };
        if invite.is_expired(now) {
            self.active.remove(invite_id);
            return Err(ConnectError::InviteExpired);
        }
        if !constant_time_eq(invite.nonce.as_bytes(), nonce.as_bytes()) {
            return Err(ConnectError::Pairing("invite nonce mismatch".into()));
        }
        let consumed = self.active.remove(invite_id).unwrap();
        self.consumed.insert(invite_id.to_string());
        Ok(consumed)
    }

    pub fn prune(&mut self, now_unix: i64) {
        self.active.retain(|_, v| !v.is_expired(now_unix));
    }
}

/// Format an 8-byte TLS exporter output as a 6-digit human verification code.
pub fn format_pairing_code(exporter_bytes: &[u8; 8]) -> String {
    format!("{:06}", u64::from_be_bytes(*exporter_bytes) % 1_000_000)
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_round_trip_single_use_and_replay_rejection() {
        let fp = Fingerprint::from_digest_bytes(&[0x11; 32]).unwrap();
        let addr: SocketAddr = "127.0.0.1:44444".parse().unwrap();
        let invite = PairingInvite::generate(fp, addr, "Desk".into(), 60).unwrap();
        let json = invite.to_qr_json().unwrap();
        let parsed = PairingInvite::from_qr_json(&json).unwrap();
        assert_eq!(parsed, invite);

        let mut reg = InviteRegistry::default();
        reg.register(invite.clone());

        // Wrong nonce rejected without consuming.
        assert!(
            reg.verify_and_consume(&invite.invite_id, &"0".repeat(64))
                .is_err()
        );

        // Valid first use succeeds.
        assert!(
            reg.verify_and_consume(&invite.invite_id, &invite.nonce)
                .is_ok()
        );

        // Replay must be rejected.
        let err = reg
            .verify_and_consume(&invite.invite_id, &invite.nonce)
            .unwrap_err();
        assert!(matches!(err, ConnectError::InviteReplayed));
    }

    #[test]
    fn expired_invite_rejected() {
        let fp = Fingerprint::from_digest_bytes(&[0x22; 32]).unwrap();
        let addr: SocketAddr = "127.0.0.1:44445".parse().unwrap();
        let mut invite = PairingInvite::generate(fp, addr, "Phone".into(), 60).unwrap();
        invite.expires_at_unix = now_unix() - 1;
        let mut reg = InviteRegistry::default();
        reg.active.insert(invite.invite_id.clone(), invite.clone());
        let err = reg
            .verify_and_consume(&invite.invite_id, &invite.nonce)
            .unwrap_err();
        assert!(matches!(err, ConnectError::InviteExpired));
    }
}
