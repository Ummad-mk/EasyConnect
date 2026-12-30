//! Universal clipboard event model, echo-loop prevention, TTL expiry, and permission guards.
//!
//! Design rules (from EasyConnect Master Plan §11):
//! - Disabled / default-deny per peer (`Capability::ClipboardSend` / `ClipboardReceive`).
//! - Bounded payload size (`MAX_CLIPBOARD_TEXT_BYTES`); larger items go through EasyDrop.
//! - Never silently overwrite a newer local clipboard; incoming items wait in a bounded
//!   pending slot with source device, timestamp, and TTL.
//! - Deduplicate seen event IDs to prevent infinite rebroadcast loops.
//! - Honor sensitive/excluded hints without claiming perfect secret detection.

use std::collections::{HashMap, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use connect_core::{Capability, ConnectError, DeviceId, PermissionPolicy, Result};
use connect_protocol::{ClipboardData, ClipboardOffer};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

/// Maximum UTF-8 text payload allowed inline in clipboard events (1 MiB).
pub const MAX_CLIPBOARD_TEXT_BYTES: usize = 1 << 20;

/// Default clipboard event lifetime (5 minutes).
pub const DEFAULT_CLIPBOARD_TTL_SECS: i64 = 300;

/// Maximum number of event IDs kept in the echo-loop cache.
pub const DEFAULT_SEEN_CACHE_CAP: usize = 512;

/// Metadata for an incoming clipboard item waiting for explicit user accept/copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingClipboardItem {
    pub event_id: String,
    pub origin_device: DeviceId,
    pub mime_type: String,
    pub text: String,
    pub blake3_digest: String,
    pub received_at_unix: i64,
    pub expires_at_unix: i64,
}

impl PendingClipboardItem {
    pub fn is_expired(&self, now: i64) -> bool {
        now > self.expires_at_unix
    }
}

/// Build a validated outgoing text clipboard offer + data pair.
pub fn build_text_event(
    origin_device: DeviceId,
    text: &str,
    ttl_secs: i64,
    sensitive_hint: bool,
) -> Result<(ClipboardOffer, ClipboardData)> {
    if sensitive_hint {
        return Err(ConnectError::PermissionDenied(
            "clipboard item marked sensitive; excluded from sync".into(),
        ));
    }
    if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
        return Err(ConnectError::QuotaExceeded(format!(
            "clipboard text {} bytes exceeds limit {MAX_CLIPBOARD_TEXT_BYTES}; use EasyDrop instead",
            text.len()
        )));
    }
    let rng = SystemRandom::new();
    let mut id_bytes = [0u8; 16];
    rng.fill(&mut id_bytes)
        .map_err(|_| ConnectError::Protocol("failed to generate clipboard event id".into()))?;
    let event_id: String = id_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let blake3_digest = blake3::hash(text.as_bytes()).to_hex().to_string();
    let expires_at_unix = now_unix().saturating_add(ttl_secs.clamp(10, 3600));

    let offer = ClipboardOffer {
        event_id: event_id.clone(),
        origin_device: origin_device.clone(),
        mime_type: "text/plain;charset=utf-8".into(),
        size: text.len() as u64,
        blake3_digest,
        expires_at_unix,
    };
    let data = ClipboardData {
        event_id,
        origin_device,
        mime_type: "text/plain;charset=utf-8".into(),
        text: text.to_string(),
        expires_at_unix,
    };
    Ok((offer, data))
}

/// Verify an incoming clipboard offer against peer permissions, size limit, MIME type, and expiry.
pub fn validate_incoming_offer(
    offer: &ClipboardOffer,
    policy: &PermissionPolicy,
    now: i64,
) -> Result<()> {
    if !policy.is_permitted(Capability::ClipboardReceive) {
        return Err(ConnectError::PermissionDenied(
            Capability::ClipboardReceive.as_str().into(),
        ));
    }
    if offer.event_id.is_empty() || offer.event_id.len() > 128 {
        return Err(ConnectError::Protocol("invalid clipboard event_id".into()));
    }
    if !offer.mime_type.starts_with("text/plain") {
        return Err(ConnectError::Protocol(format!(
            "unsupported clipboard MIME type: {}",
            offer.mime_type
        )));
    }
    if offer.size as usize > MAX_CLIPBOARD_TEXT_BYTES {
        return Err(ConnectError::QuotaExceeded(format!(
            "clipboard offer {} bytes exceeds limit {MAX_CLIPBOARD_TEXT_BYTES}",
            offer.size
        )));
    }
    if now > offer.expires_at_unix {
        return Err(ConnectError::Protocol("clipboard offer expired".into()));
    }
    Ok(())
}

/// Verify incoming clipboard payload matches its offer digest, ID, size, and expiry.
pub fn verify_incoming_data(
    offer: &ClipboardOffer,
    data: &ClipboardData,
    now: i64,
) -> Result<PendingClipboardItem> {
    if data.event_id != offer.event_id {
        return Err(ConnectError::Protocol("clipboard event_id mismatch".into()));
    }
    if data.origin_device != offer.origin_device {
        return Err(ConnectError::Protocol(
            "clipboard origin_device mismatch".into(),
        ));
    }
    if now > data.expires_at_unix {
        return Err(ConnectError::Protocol("clipboard data expired".into()));
    }
    if data.text.len() > MAX_CLIPBOARD_TEXT_BYTES || data.text.len() as u64 != offer.size {
        return Err(ConnectError::QuotaExceeded(
            "clipboard data size mismatch or limit exceeded".into(),
        ));
    }
    let actual = blake3::hash(data.text.as_bytes()).to_hex().to_string();
    if !actual.eq_ignore_ascii_case(&offer.blake3_digest) {
        return Err(ConnectError::IntegrityMismatch {
            path: format!("clipboard:{}", data.event_id),
        });
    }
    Ok(PendingClipboardItem {
        event_id: data.event_id.clone(),
        origin_device: data.origin_device.clone(),
        mime_type: data.mime_type.clone(),
        text: data.text.clone(),
        blake3_digest: actual,
        received_at_unix: now,
        expires_at_unix: data.expires_at_unix,
    })
}

/// Bounded seen-event cache with TTL to prevent infinite clipboard echo loops.
pub struct SeenEventCache {
    cap: usize,
    order: VecDeque<String>,
    expires: HashMap<String, i64>,
}

impl Default for SeenEventCache {
    fn default() -> Self {
        Self::new(DEFAULT_SEEN_CACHE_CAP)
    }
}

impl SeenEventCache {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            order: VecDeque::new(),
            expires: HashMap::new(),
        }
    }

    /// Record `event_id` if not already seen and unexpired.
    /// Returns `true` if newly recorded, `false` if duplicate (suppress rebroadcast!).
    pub fn mark_if_new(&mut self, event_id: &str, expires_at_unix: i64, now: i64) -> bool {
        self.prune(now);
        if self.expires.contains_key(event_id) {
            return false;
        }
        while self.order.len() >= self.cap {
            if let Some(oldest) = self.order.pop_front() {
                self.expires.remove(&oldest);
            }
        }
        self.order.push_back(event_id.to_string());
        self.expires.insert(event_id.to_string(), expires_at_unix);
        true
    }

    pub fn contains(&mut self, event_id: &str, now: i64) -> bool {
        self.prune(now);
        self.expires.contains_key(event_id)
    }

    fn prune(&mut self, now: i64) {
        self.expires.retain(|_, exp| *exp >= now);
        self.order.retain(|id| self.expires.contains_key(id));
    }
}

/// Holds incoming clipboard items (bounded FIFO) awaiting explicit user copy/paste.
#[derive(Default)]
pub struct PendingClipboardQueue {
    items: VecDeque<PendingClipboardItem>,
    cap: usize,
    seen: SeenEventCache,
}

impl PendingClipboardQueue {
    pub fn new(cap: usize) -> Self {
        Self {
            items: VecDeque::new(),
            cap: cap.max(1),
            seen: SeenEventCache::default(),
        }
    }

    /// Push a verified item if not a duplicate. Returns `true` if queued, `false` if suppressed.
    pub fn push(&mut self, item: PendingClipboardItem, now: i64) -> bool {
        self.prune(now);
        if !self
            .seen
            .mark_if_new(&item.event_id, item.expires_at_unix, now)
        {
            return false;
        }
        while self.items.len() >= self.cap {
            self.items.pop_front();
        }
        self.items.push_back(item);
        true
    }

    pub fn list(&mut self, now: i64) -> Vec<PendingClipboardItem> {
        self.prune(now);
        self.items.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    fn prune(&mut self, now: i64) {
        self.items.retain(|i| !i.is_expired(now));
    }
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
    use connect_core::{Fingerprint, PermissionDecision};

    fn test_device() -> DeviceId {
        Fingerprint::from_digest_bytes(&[0x42; 32])
            .unwrap()
            .device_id()
    }

    #[test]
    fn default_deny_permission_blocks_incoming_clipboard() {
        let dev = test_device();
        let (offer, _) = build_text_event(dev, "hello", 60, false).unwrap();
        let policy = PermissionPolicy::minimal_after_pairing();
        assert!(matches!(
            validate_incoming_offer(&offer, &policy, now_unix()),
            Err(ConnectError::PermissionDenied(_))
        ));

        let mut allowed = policy;
        allowed.set(Capability::ClipboardReceive, PermissionDecision::Allow);
        assert!(validate_incoming_offer(&offer, &allowed, now_unix()).is_ok());
    }

    #[test]
    fn sensitive_hint_and_oversized_payload_are_rejected() {
        let dev = test_device();
        assert!(build_text_event(dev.clone(), "otp 123456", 60, true).is_err());
        let huge = "x".repeat(MAX_CLIPBOARD_TEXT_BYTES + 1);
        assert!(matches!(
            build_text_event(dev, &huge, 60, false),
            Err(ConnectError::QuotaExceeded(_))
        ));
    }

    #[test]
    fn digest_verification_and_loop_prevention() {
        let dev = test_device();
        let now = now_unix();
        let (offer, mut data) = build_text_event(dev, "copy me", 60, false).unwrap();
        let item = verify_incoming_data(&offer, &data, now).unwrap();

        let mut q = PendingClipboardQueue::new(10);
        assert!(q.push(item.clone(), now));
        // Duplicate event ID must be suppressed to prevent echo loops.
        assert!(!q.push(item, now));
        assert_eq!(q.list(now).len(), 1);

        // Tampered payload must fail BLAKE3 check.
        data.text = "copy XX".into();
        assert!(matches!(
            verify_incoming_data(&offer, &data, now),
            Err(ConnectError::IntegrityMismatch { .. })
        ));
    }
}
