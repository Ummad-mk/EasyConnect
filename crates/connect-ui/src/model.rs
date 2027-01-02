//! Shared UX-01 presentation models, 7-day rolling Activity filters (Q04),
//! single-recipient auto-selection (Q05), and stale-event guard.

use std::collections::HashMap;
use std::path::PathBuf;

use connect_core::{DeviceOs, PeerSummary};
use connect_ipc::{PendingOfferDto, TransferHistoryItem, TransferStateDto};

/// Rolling 7-day history retention (Q04 / §6.3). Active/recovery jobs are NEVER purged by this.
pub const HISTORY_RETENTION_SECS: i64 = 7 * 24 * 60 * 60;

/// Q04: Five persistent navigation destinations (no duplicate Sent / Received tabs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NavTab {
    #[default]
    Send,
    Activity,
    ActiveTransfers,
    Devices,
    Settings,
}

impl NavTab {
    pub const ALL: &'static [NavTab] = &[
        NavTab::Send,
        NavTab::Activity,
        NavTab::ActiveTransfers,
        NavTab::Devices,
        NavTab::Settings,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            NavTab::Send => "Send",
            NavTab::Activity => "Activity",
            NavTab::ActiveTransfers => "Active Transfers",
            NavTab::Devices => "Devices",
            NavTab::Settings => "Settings",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityDirectionFilter {
    #[default]
    All,
    Sent,
    Received,
}

impl ActivityDirectionFilter {
    pub const ALL: &'static [ActivityDirectionFilter] = &[
        ActivityDirectionFilter::All,
        ActivityDirectionFilter::Sent,
        ActivityDirectionFilter::Received,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            ActivityDirectionFilter::All => "All",
            ActivityDirectionFilter::Sent => "Sent",
            ActivityDirectionFilter::Received => "Received",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityTimeFilter {
    #[default]
    Last7Days,
    Today,
    Last3Days,
}

impl ActivityTimeFilter {
    pub const ALL: &'static [ActivityTimeFilter] = &[
        ActivityTimeFilter::Last7Days,
        ActivityTimeFilter::Today,
        ActivityTimeFilter::Last3Days,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            ActivityTimeFilter::Last7Days => "Last 7 days",
            ActivityTimeFilter::Today => "Today",
            ActivityTimeFilter::Last3Days => "Last 3 days",
        }
    }

    pub const fn window_secs(self) -> i64 {
        match self {
            ActivityTimeFilter::Last7Days => HISTORY_RETENTION_SECS,
            ActivityTimeFilter::Today => 24 * 60 * 60,
            ActivityTimeFilter::Last3Days => 3 * 24 * 60 * 60,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityStatusFilter {
    #[default]
    All,
    Completed,
    Failed,
}

impl ActivityStatusFilter {
    pub const ALL: &'static [ActivityStatusFilter] = &[
        ActivityStatusFilter::All,
        ActivityStatusFilter::Completed,
        ActivityStatusFilter::Failed,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            ActivityStatusFilter::All => "All status",
            ActivityStatusFilter::Completed => "Completed",
            ActivityStatusFilter::Failed => "Failed",
        }
    }
}

/// Filter history entries by rolling 7-day retention, direction, status, and time window.
#[cfg(test)]
pub fn filter_history(
    items: &[TransferHistoryItem],
    now_unix: i64,
    dir: ActivityDirectionFilter,
    time: ActivityTimeFilter,
) -> Vec<TransferHistoryItem> {
    filter_history_full(items, now_unix, dir, time, ActivityStatusFilter::All)
}

pub fn filter_history_full(
    items: &[TransferHistoryItem],
    now_unix: i64,
    dir: ActivityDirectionFilter,
    time: ActivityTimeFilter,
    status: ActivityStatusFilter,
) -> Vec<TransferHistoryItem> {
    let retention_cutoff = now_unix.saturating_sub(HISTORY_RETENTION_SECS);
    let window_cutoff = now_unix.saturating_sub(time.window_secs());
    let cutoff = retention_cutoff.max(window_cutoff);
    items
        .iter()
        .filter(|it| it.completed_at_unix >= cutoff)
        .filter(|it| match dir {
            ActivityDirectionFilter::All => true,
            ActivityDirectionFilter::Sent => it.direction.eq_ignore_ascii_case("send"),
            ActivityDirectionFilter::Received => it.direction.eq_ignore_ascii_case("receive"),
        })
        .filter(|it| match status {
            ActivityStatusFilter::All => true,
            ActivityStatusFilter::Completed => it.status == "ok",
            ActivityStatusFilter::Failed => it.status != "ok",
        })
        .cloned()
        .collect()
}

/// Honest progress fraction (0.0..=1.0): never shows 1.0 before `Completed`/`Verified`.
pub fn progress_fraction(bytes_done: u64, total_bytes: u64, state: &TransferStateDto) -> f32 {
    if matches!(
        state,
        TransferStateDto::Completed | TransferStateDto::Verified
    ) {
        return 1.0;
    }
    if total_bytes == 0 {
        return 0.0;
    }
    ((bytes_done as f64 / total_bytes as f64).clamp(0.0, 0.99)) as f32
}

/// Q05: Automatically select the peer when EXACTLY ONE eligible trusted connected peer exists.
pub fn single_eligible_peer(peers: &[PeerSummary]) -> Option<&PeerSummary> {
    let eligible: Vec<&PeerSummary> = peers
        .iter()
        .filter(|p| p.trusted && (p.online || p.last_addr.is_some()))
        .collect();
    if eligible.len() == 1 {
        Some(eligible[0])
    } else {
        None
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
    pub local_jobs: Vec<connect_ipc::LocalSendSummary>,
    pub easyclip: std::collections::HashSet<String>,
    pub receive: HashMap<String, connect_core::PermissionDecision>,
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
            receive: HashMap::new(),
            easyclip: Default::default(),
            local_jobs: Vec::new(),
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
                Ok(_) => known = false,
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

    pub fn contains(&self, id: &str) -> bool {
        self.rows.contains_key(id)
    }

    pub fn remove(&mut self, id: &str) {
        self.rows.remove(id);
    }

    pub fn active(&self) -> Vec<ActiveTransferRow> {
        let mut v: Vec<_> = self.rows.values().cloned().collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.revision));
        v
    }

    pub fn count(&self) -> usize {
        self.rows
            .values()
            .filter(|r| !is_terminal(&r.state))
            .count()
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
        assert_eq!(t.count(), 0);
    }

    #[test]
    fn activity_filter_enforces_seven_day_retention_and_direction() {
        let now = 10_000_000i64;
        let items = vec![
            TransferHistoryItem {
                bytes_per_sec: None,
                transfer_id: "old".into(),
                peer_id: "p1".into(),
                direction: "send".into(),
                total_bytes: 100,
                item_count: 1,
                status: "ok".into(),
                error: None,
                completed_at_unix: now - HISTORY_RETENTION_SECS - 10,
            },
            TransferHistoryItem {
                bytes_per_sec: None,
                transfer_id: "recent-send".into(),
                peer_id: "p1".into(),
                direction: "send".into(),
                total_bytes: 200,
                item_count: 1,
                status: "ok".into(),
                error: None,
                completed_at_unix: now - 3600,
            },
            TransferHistoryItem {
                bytes_per_sec: None,
                transfer_id: "recent-recv".into(),
                peer_id: "p1".into(),
                direction: "receive".into(),
                total_bytes: 300,
                item_count: 1,
                status: "ok".into(),
                error: None,
                completed_at_unix: now - 2 * 86_400,
            },
        ];
        assert_eq!(
            filter_history(
                &items,
                now,
                ActivityDirectionFilter::All,
                ActivityTimeFilter::Last7Days
            )
            .len(),
            2
        );
        assert_eq!(
            filter_history(
                &items,
                now,
                ActivityDirectionFilter::Sent,
                ActivityTimeFilter::Today
            )
            .len(),
            1
        );
        assert_eq!(
            filter_history(
                &items,
                now,
                ActivityDirectionFilter::Received,
                ActivityTimeFilter::Today
            )
            .len(),
            0
        );
    }

    #[test]
    fn progress_never_reaches_full_before_completed() {
        assert!(progress_fraction(100, 100, &TransferStateDto::Transferring) < 1.0);
        assert!(progress_fraction(100, 100, &TransferStateDto::Verifying) < 1.0);
        assert_eq!(
            progress_fraction(100, 100, &TransferStateDto::Completed),
            1.0
        );
        assert_eq!(progress_fraction(0, 0, &TransferStateDto::Queued), 0.0);
    }
}
