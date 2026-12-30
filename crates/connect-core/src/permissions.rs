//! Default-deny per-peer capability and permission model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Individual sensitive capabilities governed per trusted peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    TransferReceive,
    TransferSend,
    ClipboardReceive,
    ClipboardSend,
    DeviceStatus,
    RingDevice,
    Notifications,
    RemoteFilesRead,
    RemoteFilesWrite,
    RemoteInput,
    RemoteActions,
}

impl Capability {
    pub const ALL: &'static [Capability] = &[
        Capability::TransferReceive,
        Capability::TransferSend,
        Capability::ClipboardReceive,
        Capability::ClipboardSend,
        Capability::DeviceStatus,
        Capability::RingDevice,
        Capability::Notifications,
        Capability::RemoteFilesRead,
        Capability::RemoteFilesWrite,
        Capability::RemoteInput,
        Capability::RemoteActions,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Capability::TransferReceive => "transfer_receive",
            Capability::TransferSend => "transfer_send",
            Capability::ClipboardReceive => "clipboard_receive",
            Capability::ClipboardSend => "clipboard_send",
            Capability::DeviceStatus => "device_status",
            Capability::RingDevice => "ring_device",
            Capability::Notifications => "notifications",
            Capability::RemoteFilesRead => "remote_files_read",
            Capability::RemoteFilesWrite => "remote_files_write",
            Capability::RemoteInput => "remote_input",
            Capability::RemoteActions => "remote_actions",
        }
    }
}

/// Enforcement decision for a capability.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionDecision {
    #[default]
    Deny,
    Prompt,
    Allow,
}

/// Per-peer permission table. Every sensitive capability defaults to `Deny`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionPolicy {
    grants: BTreeMap<Capability, PermissionDecision>,
}

impl Default for PermissionPolicy {
    fn default() -> Self {
        Self::minimal_after_pairing()
    }
}

impl PermissionPolicy {
    /// Least-privilege default immediately after pairing:
    /// receiving files prompts the user; sending is permitted; all other capabilities are denied.
    pub fn minimal_after_pairing() -> Self {
        let mut grants = BTreeMap::new();
        for &cap in Capability::ALL {
            grants.insert(cap, PermissionDecision::Deny);
        }
        grants.insert(Capability::TransferReceive, PermissionDecision::Prompt);
        grants.insert(Capability::TransferSend, PermissionDecision::Allow);
        Self { grants }
    }

    pub fn decision(&self, cap: Capability) -> PermissionDecision {
        self.grants
            .get(&cap)
            .copied()
            .unwrap_or(PermissionDecision::Deny)
    }

    pub fn is_permitted(&self, cap: Capability) -> bool {
        self.decision(cap) != PermissionDecision::Deny
    }

    pub fn set(&mut self, cap: Capability, decision: PermissionDecision) {
        self.grants.insert(cap, decision);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Capability, &PermissionDecision)> {
        self.grants.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_defaults_are_least_privilege() {
        let p = PermissionPolicy::minimal_after_pairing();
        assert_eq!(
            p.decision(Capability::TransferReceive),
            PermissionDecision::Prompt
        );
        assert_eq!(
            p.decision(Capability::TransferSend),
            PermissionDecision::Allow
        );
        assert_eq!(
            p.decision(Capability::ClipboardReceive),
            PermissionDecision::Deny
        );
        assert_eq!(
            p.decision(Capability::Notifications),
            PermissionDecision::Deny
        );
        assert_eq!(
            p.decision(Capability::RemoteFilesRead),
            PermissionDecision::Deny
        );
        assert_eq!(
            p.decision(Capability::RemoteInput),
            PermissionDecision::Deny
        );
        assert_eq!(
            p.decision(Capability::RemoteActions),
            PermissionDecision::Deny
        );
    }
}
