//! Connection state machine and bounded exponential retry backoff.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Peer connection lifecycle state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    #[default]
    Offline,
    Discovered,
    Connecting,
    Authenticating,
    Connected,
    Suspended,
    RetryWait,
    PermissionNeeded,
    Revoked,
}

/// Transition triggers for [`ConnectionState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionEvent {
    PeerDiscovered,
    ConnectStarted,
    TransportEstablished,
    Authenticated,
    SystemSuspended,
    SystemResumed,
    Disconnected,
    PermissionMissing,
    RevokedByUser,
    StoppedByUser,
}

impl ConnectionState {
    pub fn transition(self, event: ConnectionEvent) -> Self {
        match event {
            ConnectionEvent::RevokedByUser => Self::Revoked,
            ConnectionEvent::StoppedByUser => Self::Offline,
            ConnectionEvent::PermissionMissing => Self::PermissionNeeded,
            ConnectionEvent::SystemSuspended if self == Self::Connected => Self::Suspended,
            ConnectionEvent::SystemResumed if self == Self::Suspended => Self::Discovered,
            ConnectionEvent::PeerDiscovered if matches!(self, Self::Offline | Self::RetryWait) => {
                Self::Discovered
            }
            ConnectionEvent::ConnectStarted
                if matches!(self, Self::Discovered | Self::RetryWait | Self::Offline) =>
            {
                Self::Connecting
            }
            ConnectionEvent::TransportEstablished if self == Self::Connecting => {
                Self::Authenticating
            }
            ConnectionEvent::Authenticated if self == Self::Authenticating => Self::Connected,
            ConnectionEvent::Disconnected
                if matches!(
                    self,
                    Self::Connecting | Self::Authenticating | Self::Connected | Self::Suspended
                ) =>
            {
                Self::RetryWait
            }
            _ => self,
        }
    }
}

/// Bounded exponential retry backoff (default 1s to 30s).
#[derive(Clone, Debug)]
pub struct RetryBackoff {
    min: Duration,
    max: Duration,
    attempt: u32,
}

impl Default for RetryBackoff {
    fn default() -> Self {
        Self::new(Duration::from_secs(1), Duration::from_secs(30))
    }
}

impl RetryBackoff {
    pub fn new(min: Duration, max: Duration) -> Self {
        Self {
            min,
            max: max.max(min),
            attempt: 0,
        }
    }

    pub fn next_delay(&mut self) -> Duration {
        let factor = 1_u32.checked_shl(self.attempt.min(16)).unwrap_or(u32::MAX);
        self.attempt = self.attempt.saturating_add(1);
        self.min.saturating_mul(factor).min(self.max)
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_machine_and_revocation() {
        let s = ConnectionState::Offline
            .transition(ConnectionEvent::PeerDiscovered)
            .transition(ConnectionEvent::ConnectStarted)
            .transition(ConnectionEvent::TransportEstablished)
            .transition(ConnectionEvent::Authenticated);
        assert_eq!(s, ConnectionState::Connected);
        assert_eq!(
            s.transition(ConnectionEvent::SystemSuspended)
                .transition(ConnectionEvent::SystemResumed),
            ConnectionState::Discovered
        );
        assert_eq!(
            s.transition(ConnectionEvent::RevokedByUser),
            ConnectionState::Revoked
        );
    }

    #[test]
    fn backoff_is_exponential_and_capped() {
        let mut b = RetryBackoff::new(Duration::from_secs(1), Duration::from_secs(30));
        assert_eq!(b.next_delay(), Duration::from_secs(1));
        assert_eq!(b.next_delay(), Duration::from_secs(2));
        assert_eq!(b.next_delay(), Duration::from_secs(4));
        assert_eq!(b.next_delay(), Duration::from_secs(8));
        assert_eq!(b.next_delay(), Duration::from_secs(16));
        assert_eq!(b.next_delay(), Duration::from_secs(30));
        assert_eq!(b.next_delay(), Duration::from_secs(30));
        b.reset();
        assert_eq!(b.next_delay(), Duration::from_secs(1));
    }
}
