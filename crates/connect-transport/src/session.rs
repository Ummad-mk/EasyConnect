//! Thread-safe registry of active QUIC connections keyed by `DeviceId`.
//!
//! Enables live online status reporting, immediate mid-session termination on revocation,
//! and clean shutdown when the user stops connectivity.

use std::collections::HashMap;
use std::sync::Mutex;

use connect_core::DeviceId;

/// Tracks active peer connections for deterministic session management and instant revocation.
#[derive(Default)]
pub struct SessionCoordinator {
    active: Mutex<HashMap<DeviceId, Vec<quinn::Connection>>>,
}

impl SessionCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an authenticated peer connection.
    pub fn register(&self, device_id: DeviceId, conn: quinn::Connection) {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let list = map.entry(device_id).or_default();
        list.retain(|c| c.close_reason().is_none());
        list.push(conn);
    }

    /// Remove a specific connection (identified by QUIC stable ID) after it closes.
    pub fn unregister(&self, device_id: &DeviceId, conn: &quinn::Connection) {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let stable_id = conn.stable_id();
        if let Some(list) = map.get_mut(device_id) {
            list.retain(|c| c.stable_id() != stable_id && c.close_reason().is_none());
            if list.is_empty() {
                map.remove(device_id);
            }
        }
    }

    /// Immediately close all live connections belonging to `device_id`.
    /// Returns the number of connections forcibly closed.
    pub fn revoke_and_close(&self, device_id: &DeviceId) -> usize {
        let conns = {
            let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(device_id).unwrap_or_default()
        };
        let mut closed = 0usize;
        for conn in conns {
            if conn.close_reason().is_none() {
                conn.close(3u32.into(), b"peer revoked");
                closed += 1;
            }
        }
        closed
    }

    /// Close all active sessions (used when stopping connectivity).
    pub fn close_all(&self, reason: &'static [u8]) {
        let all: Vec<quinn::Connection> = {
            let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().flat_map(|(_, v)| v).collect()
        };
        for conn in all {
            if conn.close_reason().is_none() {
                conn.close(0u32.into(), reason);
            }
        }
    }

    /// Return one live connection belonging to `device_id`, if currently connected.
    pub fn get_live(&self, device_id: &DeviceId) -> Option<quinn::Connection> {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let list = map.get_mut(device_id)?;
        list.retain(|c| c.close_reason().is_none());
        if list.is_empty() {
            map.remove(device_id);
            return None;
        }
        list.last().cloned()
    }

    /// Whether `device_id` currently has at least one live connection.
    pub fn is_online(&self, device_id: &DeviceId) -> bool {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(list) = map.get_mut(device_id) {
            list.retain(|c| c.close_reason().is_none());
            if list.is_empty() {
                map.remove(device_id);
                return false;
            }
            return true;
        }
        false
    }

    /// Number of peers with at least one active connection.
    pub fn active_peer_count(&self) -> usize {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, list| {
            list.retain(|c| c.close_reason().is_none());
            !list.is_empty()
        });
        map.len()
    }
}
