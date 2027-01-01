//! Core identity and device domain types.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{ConnectError, Result};

/// Maximum display length for a peer device name (in Unicode scalar values).
pub const MAX_DEVICE_NAME_CHARS: usize = 64;

/// Length of a SHA-256 certificate fingerprint in lowercase hex.
pub const FINGERPRINT_HEX_LEN: usize = 64;

/// Length of a short `DeviceId` derived from the leading bytes of the fingerprint.
pub const DEVICE_ID_HEX_LEN: usize = 20;

/// SHA-256 fingerprint of a peer's X.509 certificate (64 lowercase hex chars).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Fingerprint(String);

impl Fingerprint {
    pub fn parse(raw: &str) -> Result<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.len() != FINGERPRINT_HEX_LEN || !lower.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ConnectError::InvalidFingerprint(raw.to_string()));
        }
        Ok(Self(lower))
    }

    pub fn from_digest_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != 32 {
            return Err(ConnectError::InvalidFingerprint(format!(
                "expected 32 bytes, got {}",
                bytes.len()
            )));
        }
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self(hex))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn device_id(&self) -> DeviceId {
        DeviceId(self.0[..DEVICE_ID_HEX_LEN].to_string())
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Stable device identifier derived from the first 20 hex chars of [`Fingerprint`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn parse(raw: &str) -> Result<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.len() != DEVICE_ID_HEX_LEN || !lower.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ConnectError::InvalidDeviceId(raw.to_string()));
        }
        Ok(Self(lower))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Supported operating systems.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceOs {
    Windows,
    Android,
    Linux,
    Macos,
    Ios,
    #[default]
    Unknown,
}

impl DeviceOs {
    pub fn current() -> Self {
        #[cfg(target_os = "windows")]
        return Self::Windows;
        #[cfg(target_os = "android")]
        return Self::Android;
        #[cfg(target_os = "linux")]
        return Self::Linux;
        #[cfg(target_os = "macos")]
        return Self::Macos;
        #[cfg(target_os = "ios")]
        return Self::Ios;
        #[cfg(not(any(
            target_os = "windows",
            target_os = "android",
            target_os = "linux",
            target_os = "macos",
            target_os = "ios"
        )))]
        return Self::Unknown;
    }
}

/// Discovery and connection visibility level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// Not advertised; incoming connections refused.
    Off,
    /// Only paired/trusted peers may connect; minimal opaque mDNS metadata.
    #[default]
    Trusted,
    /// Temporarily visible for pairing mode.
    Pairing,
}

/// Summary view of a peer exposed over IPC/UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSummary {
    pub id: DeviceId,
    pub name: String,
    pub os: DeviceOs,
    pub trusted: bool,
    pub online: bool,
    pub last_seen_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_addr: Option<String>,
}

/// Sanitize a peer-provided display name (strip control characters and bound length).
pub fn normalize_device_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_DEVICE_NAME_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "EasyConnect Device".to_string()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_and_device_id_round_trip() {
        let digest = [0xab_u8; 32];
        let fp = Fingerprint::from_digest_bytes(&digest).unwrap();
        assert_eq!(fp.as_str().len(), 64);
        assert_eq!(fp.device_id().as_str(), "abababababababababab");
        assert!(Fingerprint::parse("not-hex").is_err());
        assert!(DeviceId::parse("1234").is_err());
    }

    #[test]
    fn device_name_sanitizes_control_and_bounds_length() {
        let dirty = format!("  My\u{0007}PC\n{}  ", "a".repeat(200));
        let clean = normalize_device_name(&dirty);
        assert!(!clean.chars().any(|c| c.is_control()));
        assert!(clean.chars().count() <= MAX_DEVICE_NAME_CHARS);
        assert_eq!(normalize_device_name("\n\t  "), "EasyConnect Device");
    }
}
