//! Shared UX-01 presentation models and stale-event guard for EasyConnect UI.
//! Pure data structures (no GPU or I/O) so they can be unit-tested independently.

use std::collections::HashMap;
use std::path::PathBuf;

use connect_core::{DeviceOs, PeerSummary};
use connect_ipc::{PendingOfferDto, TransferHistoryItem, TransferStateDto};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NavTab {
    #[default]
    Send,
    Activity,
    Devices,
    Settings,
}

impl NavTab {
    pub const ALL: &'static [NavTab] = &[
        NavTab::Send,
        NavTab::Activity,
        NavTab::Devices,
        NavTab::Settings,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            NavTab::Send => "Send",
            NavTab::Activity => "Activity",
            NavTab::Devices => "Devices",
            NavTab::Settings => "Settings",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSnapshot {
    pub online: bool,
    pub device_id: String,
    pub device_name: String,
    pub trusted_count: usize,
    pub active_sessions: usize,
    pub listening_port: Option<u16>,
    pub peers: Vec<PeerSummary>,
    pub history: Vec<TransferHistoryItem>,
    pub pending_offers: Vec<PendingOfferDto>,
}

impl Default for AgentSnapshot {
    fn default() -> Self {
        Self {
            online: false,
            device_id: String::new(),
            device_name: "This PC".into(),
            trusted_count: 0,
            active_sessions: 0,
            listening_port: None,
            peers: Vec::new(),
            history: Vec::new(),
            pending_offers: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedSummary {
    pub paths: Vec<PathBuf>,
    pub total_bytes: u64,
    pub size_known: bool,
}

impl SelectedSummary {
    pub fn from_paths(paths: Vec<PathBuf>) -> Self {
        let mut total = 0u64;
        let mut known = true;
        for p in &paths {
            match std::fs::metadata(p) {
                Ok(m) if m.is_file() => total = total.saturating_add(m.len()),
                Ok(_) => known = false, // directory size computed in background on send
                Err(_) => known = false,
            }
        }
        Self {
            paths,
            total_bytes: total,
            size_known: known,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveTransferRow {
    pub transfer_id: String,
    pub operation_id: String,
    pub peer_name: String,
    pub item_count: usize,
    pub bytes_done: u64,
    pub total_bytes: u64,
    pub state: TransferStateDto,
    pub revision: u64,
    pub error: Option<String>,
}

/// Guards against out-of-order/stale updates and preserves terminal transfer outcomes.
#[derive(Default)]
pub struct TransferTracker {
    rows: HashMap<String, ActiveTransferRow>,
}

impl TransferTracker {
    pub fn apply(&mut self, incoming: ActiveTransferRow) -> bool {
        if let Some(existing) = self.rows.get(&incoming.transfer_id) {
            if is_terminal(&existing.state) {
                return false;
            }
            if incoming.revision < existing.revision {
                return false;
            }
        }
        self.rows.insert(incoming.transfer_id.clone(), incoming);
        true
    }

    pub fn active(&self) -> Vec<ActiveTransferRow> {
        let mut v: Vec<_> = self.rows.values().cloned().collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.revision));
        v
    }

    #[cfg(test)]
    pub fn has_non_terminal(&self) -> bool {
        self.rows.values().any(|r| !is_terminal(&r.state))
    }
}

pub fn is_terminal(state: &TransferStateDto) -> bool {
    matches!(
        state,
        TransferStateDto::Completed
            | TransferStateDto::Rejected
            | TransferStateDto::Expired
            | TransferStateDto::Cancelled
            | TransferStateDto::Revoked
            | TransferStateDto::Failed
    )
}

pub fn state_label(state: &TransferStateDto) -> &'static str {
    match state {
        TransferStateDto::Selected => "Selected",
        TransferStateDto::Queued => "Waiting for device",
        TransferStateDto::AwaitingApproval => "Waiting for approval",
        TransferStateDto::Offered => "Offering",
        TransferStateDto::Accepted => "Accepted",
        TransferStateDto::Transferring | TransferStateDto::Running => "Transferring",
        TransferStateDto::Verifying => "Verifying",
        TransferStateDto::Verified => "Verified",
        TransferStateDto::Completed => "Completed",
        TransferStateDto::Rejected => "Declined",
        TransferStateDto::Expired => "Expired",
        TransferStateDto::Paused => "Paused",
        TransferStateDto::Cancelled => "Cancelled",
        TransferStateDto::Revoked => "Revoked",
        TransferStateDto::Failed => "Failed",
    }
}

pub fn os_label(os: DeviceOs) -> &'static str {
    match os {
        DeviceOs::Windows => "Windows",
        DeviceOs::Android => "Android",
        DeviceOs::Linux => "Linux",
        DeviceOs::Macos => "macOS",
        DeviceOs::Ios => "iOS",
        DeviceOs::Unknown => "Device",
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.0} KB", bytes as f64 / 1_000.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_rejects_stale_and_post_terminal_updates() {
        let mut t = TransferTracker::default();
        assert!(t.apply(ActiveTransferRow {
            transfer_id: "tx-1".into(),
            operation_id: "op-1".into(),
            peer_name: "Phone".into(),
            item_count: 1,
            bytes_done: 50,
            total_bytes: 100,
            state: TransferStateDto::Transferring,
            revision: 2,
            error: None,
        }));
        // Stale revision dropped.
        assert!(!t.apply(ActiveTransferRow {
            transfer_id: "tx-1".into(),
            operation_id: "op-1".into(),
            peer_name: "Phone".into(),
            item_count: 1,
            bytes_done: 10,
            total_bytes: 100,
            state: TransferStateDto::Transferring,
            revision: 1,
            error: None,
        }));
        // Terminal transition accepted.
        assert!(t.apply(ActiveTransferRow {
            transfer_id: "tx-1".into(),
            operation_id: "op-1".into(),
            peer_name: "Phone".into(),
            item_count: 1,
            bytes_done: 100,
            total_bytes: 100,
            state: TransferStateDto::Completed,
            revision: 3,
            error: None,
        }));
        // Post-terminal update rejected.
        assert!(!t.apply(ActiveTransferRow {
            transfer_id: "tx-1".into(),
            operation_id: "op-1".into(),
            peer_name: "Phone".into(),
            item_count: 1,
            bytes_done: 100,
            total_bytes: 100,
            state: TransferStateDto::Failed,
            revision: 4,
            error: Some("late".into()),
        }));
        assert!(!t.has_non_terminal());
    }
}
