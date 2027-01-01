//! Pending incoming consent registry and local-send validation/idempotency helpers.
//!
//! Enforces the EasySystem `transfer-consent-v1` contract:
//! - Default to explicit approval with a 60-second expiry (no silent auto-accept).
//! - Single-owner UI claim lease (`easyspace` / `easyfiles` / `hub`).
//! - Late second decisions return the existing terminal state without mutating it.
//! - Local file sends accept 1..=100 regular local files (no directories or symlinks)
//!   and compute a deterministic BLAKE3 fingerprint for durable idempotency checks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use connect_ipc::{ConsentDecision, PendingOfferDto, SurfaceOwner, TransferStateDto};
use connect_transfer::blake3_hex;

/// Default expiry for incoming transfer approval prompts (seconds).
pub const DEFAULT_OFFER_EXPIRY_SECS: i64 = 60;
/// Maximum number of paths accepted in a single `send_local_files` request.
pub const MAX_LOCAL_SEND_PATHS: usize = 100;
/// Bounds for `claim_offer` lease duration (seconds).
pub const MIN_CLAIM_LEASE_SECS: u32 = 5;
pub const MAX_CLAIM_LEASE_SECS: u32 = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsentError {
    NotFound,
    Expired,
}

impl ConsentError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Expired => "expired",
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::NotFound => "pending offer not found",
            Self::Expired => "pending offer expired before approval",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimOutcome {
    pub claimed: bool,
    pub owner: SurfaceOwner,
    pub claim_expires_at_unix: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecideOutcome {
    pub state: TransferStateDto,
    pub already_decided: bool,
}

struct PendingEntry {
    dto: PendingOfferDto,
    state: TransferStateDto,
    responder: Option<mpsc::Sender<ConsentDecision>>,
}

/// Thread-safe registry of incoming offers awaiting explicit user approval.
pub struct PendingOfferRegistry {
    entries: Mutex<HashMap<String, PendingEntry>>,
}

impl Default for PendingOfferRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PendingOfferRegistry {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Registers a pending incoming offer and returns the oneshot-like receiver
    /// awaited by the incoming transfer task.
    #[allow(clippy::too_many_arguments)]
    pub fn register_incoming(
        &self,
        offer_id: String,
        device_id: String,
        peer_name: String,
        item_count: u32,
        total_bytes: u64,
        now_unix: i64,
        expiry_secs: i64,
    ) -> mpsc::Receiver<ConsentDecision> {
        let (tx, rx) = mpsc::channel();
        let ttl = expiry_secs.max(1);
        let entry = PendingEntry {
            dto: PendingOfferDto {
                offer_id: offer_id.clone(),
                device_id,
                peer_name,
                item_count,
                total_bytes,
                created_at_unix: now_unix,
                expires_at_unix: now_unix.saturating_add(ttl),
                claim_owner: None,
                claim_expires_at_unix: None,
            },
            state: TransferStateDto::AwaitingApproval,
            responder: Some(tx),
        };
        if let Ok(mut map) = self.entries.lock() {
            map.insert(offer_id, entry);
        }
        rx
    }

    /// Lists offers that are still awaiting approval and have not expired.
    pub fn list_pending(&self, now_unix: i64) -> Vec<PendingOfferDto> {
        let Ok(mut map) = self.entries.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in map.values_mut() {
            if entry.state == TransferStateDto::AwaitingApproval
                && now_unix >= entry.dto.expires_at_unix
            {
                entry.state = TransferStateDto::Expired;
                entry.responder.take();
            }
            if entry.state == TransferStateDto::AwaitingApproval {
                if let Some(exp) = entry.dto.claim_expires_at_unix
                    && now_unix >= exp
                {
                    entry.dto.claim_owner = None;
                    entry.dto.claim_expires_at_unix = None;
                }
                out.push(entry.dto.clone());
            }
        }
        out.sort_by_key(|o| o.created_at_unix);
        out
    }

    /// Atomically acquires or rejects a single-owner presentation lease.
    pub fn claim_offer(
        &self,
        offer_id: &str,
        owner: SurfaceOwner,
        lease_secs: u32,
        now_unix: i64,
    ) -> Result<ClaimOutcome, ConsentError> {
        let mut map = self.entries.lock().map_err(|_| ConsentError::NotFound)?;
        let entry = map.get_mut(offer_id).ok_or(ConsentError::NotFound)?;
        if entry.state == TransferStateDto::AwaitingApproval
            && now_unix >= entry.dto.expires_at_unix
        {
            entry.state = TransferStateDto::Expired;
            entry.responder.take();
        }
        if entry.state != TransferStateDto::AwaitingApproval {
            return Err(ConsentError::Expired);
        }

        let lease = i64::from(lease_secs.clamp(MIN_CLAIM_LEASE_SECS, MAX_CLAIM_LEASE_SECS));
        let active_owner = entry
            .dto
            .claim_owner
            .zip(entry.dto.claim_expires_at_unix)
            .filter(|(_, exp)| now_unix < *exp);

        match active_owner {
            Some((current, exp)) if current != owner => Ok(ClaimOutcome {
                claimed: false,
                owner: current,
                claim_expires_at_unix: Some(exp),
            }),
            _ => {
                let exp = now_unix
                    .saturating_add(lease)
                    .min(entry.dto.expires_at_unix);
                entry.dto.claim_owner = Some(owner);
                entry.dto.claim_expires_at_unix = Some(exp);
                Ok(ClaimOutcome {
                    claimed: true,
                    owner,
                    claim_expires_at_unix: Some(exp),
                })
            }
        }
    }

    /// Applies an explicit accept/reject decision. A late second decision returns
    /// `already_decided: true` with the existing state instead of mutating it.
    pub fn decide_offer(
        &self,
        offer_id: &str,
        decision: ConsentDecision,
        _owner: Option<SurfaceOwner>,
        now_unix: i64,
    ) -> Result<DecideOutcome, ConsentError> {
        let mut map = self.entries.lock().map_err(|_| ConsentError::NotFound)?;
        let entry = map.get_mut(offer_id).ok_or(ConsentError::NotFound)?;

        if entry.state == TransferStateDto::AwaitingApproval
            && now_unix >= entry.dto.expires_at_unix
        {
            entry.state = TransferStateDto::Expired;
            entry.responder.take();
            return Err(ConsentError::Expired);
        }

        if entry.state != TransferStateDto::AwaitingApproval {
            return Ok(DecideOutcome {
                state: entry.state.clone(),
                already_decided: true,
            });
        }

        let next = match decision {
            ConsentDecision::Accept => TransferStateDto::Accepted,
            ConsentDecision::Reject => TransferStateDto::Rejected,
        };
        entry.state = next.clone();
        if let Some(tx) = entry.responder.take() {
            let _ = tx.send(decision);
        }
        Ok(DecideOutcome {
            state: next,
            already_decided: false,
        })
    }

    /// Waits for an explicit user decision up to `timeout`.
    /// Returns `true` ONLY when explicitly accepted; timeout, rejection, or disconnect returns `false`.
    pub fn wait_decision(
        &self,
        offer_id: &str,
        rx: mpsc::Receiver<ConsentDecision>,
        timeout: Duration,
    ) -> bool {
        match rx.recv_timeout(timeout) {
            Ok(ConsentDecision::Accept) => true,
            Ok(ConsentDecision::Reject) => false,
            Err(_) => {
                if let Ok(mut map) = self.entries.lock()
                    && let Some(entry) = map.get_mut(offer_id)
                    && entry.state == TransferStateDto::AwaitingApproval
                {
                    entry.state = TransferStateDto::Expired;
                    entry.responder.take();
                }
                false
            }
        }
    }
}

/// Validates user-selected local files for `send_local_files`.
/// Accepts 1..=100 existing regular files (rejecting directories and symlinks).
pub fn validate_local_send_paths(
    paths: &[String],
) -> Result<(Vec<PathBuf>, u64), (&'static str, String)> {
    if paths.is_empty() {
        return Err((
            "invalid_path",
            "at least one regular file path is required".into(),
        ));
    }
    if paths.len() > MAX_LOCAL_SEND_PATHS {
        return Err((
            "too_many_items",
            format!(
                "batch limit is {MAX_LOCAL_SEND_PATHS} files (got {})",
                paths.len()
            ),
        ));
    }

    let mut validated = Vec::with_capacity(paths.len());
    let mut total_bytes = 0u64;
    for raw in paths {
        if raw.trim().is_empty() {
            return Err(("invalid_path", "empty path is not allowed".into()));
        }
        let path = Path::new(raw);
        let meta = std::fs::symlink_metadata(path).map_err(|e| {
            (
                "invalid_path",
                format!("cannot inspect path '{}': {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err((
                "invalid_path",
                format!(
                    "symlinks are not allowed in v1 local sends: {}",
                    path.display()
                ),
            ));
        }
        if !meta.is_file() {
            return Err((
                "invalid_path",
                format!(
                    "only regular files are allowed in v1 local sends: {}",
                    path.display()
                ),
            ));
        }
        total_bytes = total_bytes.saturating_add(meta.len());
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        validated.push(canonical);
    }
    Ok((validated, total_bytes))
}

/// Computes a deterministic BLAKE3 fingerprint for idempotent `send_local_files` retries.
pub fn request_fingerprint(device_id: &str, canonical_paths: &[PathBuf]) -> String {
    let mut buf = String::new();
    buf.push_str(device_id);
    buf.push('\n');
    let mut sorted: Vec<String> = canonical_paths
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    sorted.sort();
    for p in sorted {
        buf.push_str(&p);
        buf.push('\n');
    }
    blake3_hex(buf.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_race_allows_single_surface_until_lease_expires() {
        let reg = PendingOfferRegistry::new();
        let _rx = reg.register_incoming(
            "off-42".into(),
            "peer1".into(),
            "PhoneB".into(),
            2,
            1024,
            1000,
            60,
        );

        let first = reg
            .claim_offer("off-42", SurfaceOwner::Easyspace, 30, 1005)
            .unwrap();
        assert!(first.claimed);
        assert_eq!(first.owner, SurfaceOwner::Easyspace);

        let second = reg
            .claim_offer("off-42", SurfaceOwner::Easyfiles, 30, 1010)
            .unwrap();
        assert!(!second.claimed);
        assert_eq!(second.owner, SurfaceOwner::Easyspace);

        // After lease expires, another surface may claim.
        let third = reg
            .claim_offer("off-42", SurfaceOwner::Hub, 30, 1040)
            .unwrap();
        assert!(third.claimed);
        assert_eq!(third.owner, SurfaceOwner::Hub);
    }

    #[test]
    fn reject_and_late_second_decision_preserve_terminal_state() {
        let reg = PendingOfferRegistry::new();
        let rx = reg.register_incoming(
            "off-42".into(),
            "peer1".into(),
            "PhoneB".into(),
            1,
            512,
            1000,
            60,
        );

        let first = reg
            .decide_offer(
                "off-42",
                ConsentDecision::Reject,
                Some(SurfaceOwner::Easyspace),
                1010,
            )
            .unwrap();
        assert_eq!(first.state, TransferStateDto::Rejected);
        assert!(!first.already_decided);
        assert!(!reg.wait_decision("off-42", rx, Duration::from_millis(50)));

        let second = reg
            .decide_offer(
                "off-42",
                ConsentDecision::Accept,
                Some(SurfaceOwner::Hub),
                1015,
            )
            .unwrap();
        assert_eq!(second.state, TransferStateDto::Rejected);
        assert!(second.already_decided);
    }

    #[test]
    fn timeout_and_expiry_never_silently_accept() {
        let reg = PendingOfferRegistry::new();
        let rx = reg.register_incoming(
            "off-exp".into(),
            "peer1".into(),
            "PhoneB".into(),
            1,
            64,
            1000,
            60,
        );
        assert!(!reg.wait_decision("off-exp", rx, Duration::from_millis(15)));

        let err = reg
            .decide_offer(
                "off-exp",
                ConsentDecision::Accept,
                Some(SurfaceOwner::Hub),
                1005,
            )
            .unwrap();
        assert!(err.already_decided);
        assert_eq!(err.state, TransferStateDto::Expired);

        let reg2 = PendingOfferRegistry::new();
        let _rx2 = reg2.register_incoming(
            "off-old".into(),
            "peer1".into(),
            "PhoneB".into(),
            1,
            64,
            1000,
            60,
        );
        assert_eq!(
            reg2.decide_offer("off-old", ConsentDecision::Accept, None, 1060),
            Err(ConsentError::Expired)
        );
    }

    #[test]
    fn validate_local_send_paths_enforces_limits_and_regular_files() {
        assert!(matches!(
            validate_local_send_paths(&[]),
            Err(("invalid_path", _))
        ));
        let too_many: Vec<String> = (0..101).map(|i| format!("file-{i}.txt")).collect();
        assert!(matches!(
            validate_local_send_paths(&too_many),
            Err(("too_many_items", _))
        ));

        let dir = std::env::temp_dir().join(format!("ec-send-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        assert!(matches!(
            validate_local_send_paths(&[dir.to_string_lossy().to_string()]),
            Err(("invalid_path", _))
        ));
        let file = dir.join("ok.txt");
        std::fs::write(&file, b"hello").unwrap();
        let (paths, bytes) =
            validate_local_send_paths(&[file.to_string_lossy().to_string()]).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(bytes, 5);
        assert_eq!(
            request_fingerprint("peer-a", &paths),
            request_fingerprint("peer-a", &paths)
        );
        assert_ne!(
            request_fingerprint("peer-a", &paths),
            request_fingerprint("peer-b", &paths)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
