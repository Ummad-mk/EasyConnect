//! Local SQLite persistence for trusted peers, permission grants, settings, and transfer journals.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use connect_core::{
    Capability, ConnectError, DeviceId, DeviceOs, Fingerprint, PermissionDecision,
    PermissionPolicy, Result,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// Persisted record for a paired peer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPeerRecord {
    pub device_id: DeviceId,
    pub name: String,
    pub os: DeviceOs,
    pub fingerprint: Fingerprint,
    pub paired_at_unix: i64,
    pub last_seen_unix: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_addr: Option<String>,
    pub revoked: bool,
}

/// Persisted transfer history row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferHistoryRecord {
    pub bytes_per_sec: Option<u64>,
    pub transfer_id: String,
    pub peer_id: String,
    pub direction: String,
    pub total_bytes: u64,
    pub item_count: u32,
    pub status: String,
    pub error: Option<String>,
    pub completed_at_unix: i64,
}

/// Persisted idempotency record for an outgoing `send_local_files` operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSendOpRecord {
    pub operation_id: String,
    pub request_fingerprint: String,
    pub transfer_id: String,
    pub device_id: String,
    pub item_count: u32,
    pub total_bytes: u64,
    pub revision: u64,
    pub state: String,
    pub created_at_unix: i64,
    pub updated_at_unix: i64,
}

/// Result of attempting to durably register a `send_local_files` operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalSendOpOutcome {
    Created(LocalSendOpRecord),
    Deduplicated(LocalSendOpRecord),
    Conflict { existing_transfer_id: String },
}

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Change only the display label. A peer name is a private, local nickname.
    pub fn rename_device(&self, peer: Option<&DeviceId>, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || connect_core::normalize_device_name(name) != name {
            return Err(ConnectError::Storage(
                "Use 1–64 printable characters".into(),
            ));
        }
        if let Some(id) = peer {
            let changed = self
                .conn
                .execute(
                    "UPDATE trusted_peers SET name = ?1 WHERE device_id = ?2 AND revoked = 0",
                    params![name, id.as_str()],
                )
                .map_err(map_db)?;
            if changed != 1 {
                return Err(ConnectError::Storage("Device is no longer paired".into()));
            }
            Ok(())
        } else {
            self.set_setting("device_name", name)
        }
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).map_err(map_db)?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(map_db)?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "
                PRAGMA journal_mode = WAL;
                PRAGMA foreign_keys = ON;

                CREATE TABLE IF NOT EXISTS settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS trusted_peers (
                    device_id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    os TEXT NOT NULL,
                    fingerprint TEXT NOT NULL UNIQUE,
                    paired_at_unix INTEGER NOT NULL,
                    last_seen_unix INTEGER,
                    last_addr TEXT,
                    revoked INTEGER NOT NULL DEFAULT 0
                );

                CREATE TABLE IF NOT EXISTS peer_permissions (
                    device_id TEXT NOT NULL,
                    capability TEXT NOT NULL,
                    decision TEXT NOT NULL,
                    PRIMARY KEY (device_id, capability),
                    FOREIGN KEY (device_id) REFERENCES trusted_peers(device_id) ON DELETE CASCADE
                );

                CREATE TABLE IF NOT EXISTS transfer_journal (
                    transfer_id TEXT NOT NULL,
                    item_index INTEGER NOT NULL,
                    rel_path TEXT NOT NULL,
                    expected_size INTEGER NOT NULL,
                    received_bytes INTEGER NOT NULL DEFAULT 0,
                    staging_path TEXT NOT NULL,
                    updated_at_unix INTEGER NOT NULL,
                    PRIMARY KEY (transfer_id, item_index)
                );

                CREATE TABLE IF NOT EXISTS transfer_history (
                    transfer_id TEXT PRIMARY KEY,
                    peer_id TEXT NOT NULL,
                    direction TEXT NOT NULL,
                    total_bytes INTEGER NOT NULL,
                    item_count INTEGER NOT NULL,
                    status TEXT NOT NULL,
                    error TEXT,
                    completed_at_unix INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS local_send_operations (
                    operation_id TEXT PRIMARY KEY,
                    request_fingerprint TEXT NOT NULL,
                    transfer_id TEXT NOT NULL,
                    device_id TEXT NOT NULL,
                    item_count INTEGER NOT NULL,
                    total_bytes INTEGER NOT NULL,
                    revision INTEGER NOT NULL,
                    state TEXT NOT NULL,
                    created_at_unix INTEGER NOT NULL,
                    updated_at_unix INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS local_send_sources (
                    operation_id TEXT PRIMARY KEY,
                    paths_json TEXT NOT NULL,
                    FOREIGN KEY (operation_id) REFERENCES local_send_operations(operation_id) ON DELETE CASCADE
                );
                ",
            )
            .map_err(map_db)?;
        if !self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('transfer_history') WHERE name='bytes_per_sec')",
            [], |r| r.get::<_, bool>(0),
        ).map_err(map_db)? {
            self.conn.execute("ALTER TABLE transfer_history ADD COLUMN bytes_per_sec INTEGER", []).map_err(map_db)?;
        }
        // Additive migration for pre-existing databases without `last_addr`.
        let _ = self
            .conn
            .execute("ALTER TABLE trusted_peers ADD COLUMN last_addr TEXT", []);
        Ok(())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(map_db)?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_db)
    }

    /// Persist a newly paired peer with minimal default-deny permissions.
    pub fn add_trusted_peer(
        &self,
        device_id: &DeviceId,
        name: &str,
        os: DeviceOs,
        fingerprint: &Fingerprint,
    ) -> Result<()> {
        let os_str = serde_json::to_string(&os)
            .unwrap_or_else(|_| "\"unknown\"".into())
            .trim_matches('"')
            .to_string();
        let now = now_unix();
        self.conn
            .execute(
                "INSERT INTO trusted_peers (device_id, name, os, fingerprint, paired_at_unix, last_seen_unix, revoked)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, 0)
                 ON CONFLICT(device_id) DO UPDATE SET
                   name = excluded.name,
                   os = excluded.os,
                   fingerprint = excluded.fingerprint,
                   revoked = 0,
                   last_seen_unix = excluded.last_seen_unix",
                params![device_id.as_str(), name, os_str, fingerprint.as_str(), now],
            )
            .map_err(map_db)?;

        let policy = PermissionPolicy::minimal_after_pairing();
        for (&cap, &decision) in policy.iter() {
            self.set_permission(device_id, cap, decision)?;
        }
        Ok(())
    }

    pub fn get_peer(&self, device_id: &DeviceId) -> Result<Option<TrustedPeerRecord>> {
        self.conn
            .query_row(
                "SELECT device_id, name, os, fingerprint, paired_at_unix, last_seen_unix, last_addr, revoked
                 FROM trusted_peers WHERE device_id = ?1",
                params![device_id.as_str()],
                row_to_peer,
            )
            .optional()
            .map_err(map_db)
    }

    /// Cache the last authenticated socket address and refresh `last_seen_unix` for a peer.
    pub fn update_peer_endpoint(&self, device_id: &DeviceId, addr: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE trusted_peers SET last_addr = ?2, last_seen_unix = ?3 WHERE device_id = ?1",
                params![device_id.as_str(), addr, now_unix()],
            )
            .map_err(map_db)?;
        Ok(())
    }

    pub fn is_trusted_fingerprint(&self, fingerprint: &Fingerprint) -> Result<bool> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(1) FROM trusted_peers WHERE fingerprint = ?1 AND revoked = 0",
                params![fingerprint.as_str()],
                |row| row.get(0),
            )
            .map_err(map_db)?;
        Ok(count > 0)
    }

    pub fn list_trusted_peers(&self) -> Result<Vec<TrustedPeerRecord>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT device_id, name, os, fingerprint, paired_at_unix, last_seen_unix, last_addr, revoked
                 FROM trusted_peers ORDER BY paired_at_unix DESC",
            )
            .map_err(map_db)?;
        let rows = stmt.query_map([], row_to_peer).map_err(map_db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(map_db)?);
        }
        Ok(out)
    }

    pub fn revoke_peer(&self, device_id: &DeviceId) -> Result<bool> {
        let changed = self
            .conn
            .execute(
                "UPDATE trusted_peers SET revoked = 1 WHERE device_id = ?1",
                params![device_id.as_str()],
            )
            .map_err(map_db)?;
        self.conn
            .execute(
                "DELETE FROM peer_permissions WHERE device_id = ?1",
                params![device_id.as_str()],
            )
            .map_err(map_db)?;
        Ok(changed > 0)
    }

    pub fn set_permission(
        &self,
        device_id: &DeviceId,
        capability: Capability,
        decision: PermissionDecision,
    ) -> Result<()> {
        let dec_str = serde_json::to_string(&decision)
            .unwrap_or_else(|_| "\"deny\"".into())
            .trim_matches('"')
            .to_string();
        self.conn
            .execute(
                "INSERT INTO peer_permissions (device_id, capability, decision)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(device_id, capability) DO UPDATE SET decision = excluded.decision",
                params![device_id.as_str(), capability.as_str(), dec_str],
            )
            .map_err(map_db)?;
        Ok(())
    }

    pub fn get_policy(&self, device_id: &DeviceId) -> Result<PermissionPolicy> {
        let mut policy = PermissionPolicy::minimal_after_pairing();
        let mut stmt = self
            .conn
            .prepare("SELECT capability, decision FROM peer_permissions WHERE device_id = ?1")
            .map_err(map_db)?;
        let rows = stmt
            .query_map(params![device_id.as_str()], |row| {
                let cap_s: String = row.get(0)?;
                let dec_s: String = row.get(1)?;
                Ok((cap_s, dec_s))
            })
            .map_err(map_db)?;
        for r in rows {
            let (cap_s, dec_s) = r.map_err(map_db)?;
            if let (Ok(cap), Ok(dec)) = (
                serde_json::from_str::<Capability>(&format!("\"{cap_s}\"")),
                serde_json::from_str::<PermissionDecision>(&format!("\"{dec_s}\"")),
            ) {
                policy.set(cap, dec);
            }
        }
        Ok(policy)
    }

    pub fn upsert_journal_entry(
        &self,
        transfer_id: &str,
        item_index: u32,
        rel_path: &str,
        expected_size: u64,
        received_bytes: u64,
        staging_path: &str,
    ) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO transfer_journal
                 (transfer_id, item_index, rel_path, expected_size, received_bytes, staging_path, updated_at_unix)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(transfer_id, item_index) DO UPDATE SET
                   received_bytes = excluded.received_bytes,
                   staging_path = excluded.staging_path,
                   updated_at_unix = excluded.updated_at_unix",
                params![
                    transfer_id,
                    item_index,
                    rel_path,
                    expected_size as i64,
                    received_bytes as i64,
                    staging_path,
                    now_unix()
                ],
            )
            .map_err(map_db)?;
        Ok(())
    }

    pub fn journal_received_bytes(
        &self,
        transfer_id: &str,
        item_index: u32,
    ) -> Result<Option<u64>> {
        self.conn
            .query_row(
                "SELECT received_bytes FROM transfer_journal WHERE transfer_id = ?1 AND item_index = ?2",
                params![transfer_id, item_index],
                |row| row.get::<_, i64>(0).map(|v| v.max(0) as u64),
            )
            .optional()
            .map_err(map_db)
    }

    pub fn clear_journal(&self, transfer_id: &str) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM transfer_journal WHERE transfer_id = ?1",
                params![transfer_id],
            )
            .map_err(map_db)?;
        Ok(())
    }

    pub fn record_transfer(&self, rec: &TransferHistoryRecord) -> Result<()> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO transfer_history
                 (transfer_id, peer_id, direction, total_bytes, item_count, status, error, completed_at_unix, bytes_per_sec)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    rec.transfer_id,
                    rec.peer_id,
                    rec.direction,
                    rec.total_bytes as i64,
                    rec.item_count,
                    rec.status,
                    rec.error,
                    rec.completed_at_unix,
                    rec.bytes_per_sec
                ],
            )
            .map_err(map_db)?;
        Ok(())
    }

    pub fn list_history(&self, limit: usize) -> Result<Vec<TransferHistoryRecord>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT transfer_id, peer_id, direction, total_bytes, item_count, status, error, completed_at_unix, bytes_per_sec
                 FROM transfer_history ORDER BY completed_at_unix DESC LIMIT ?1",
            )
            .map_err(map_db)?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(TransferHistoryRecord {
                    transfer_id: row.get(0)?,
                    peer_id: row.get(1)?,
                    direction: row.get(2)?,
                    total_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                    item_count: row.get(4)?,
                    status: row.get(5)?,
                    error: row.get(6)?,
                    completed_at_unix: row.get(7)?,
                    bytes_per_sec: row.get(8)?,
                })
            })
            .map_err(map_db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(map_db)?);
        }
        Ok(out)
    }

    /// Look up a durable `send_local_files` operation by client `operation_id`.
    pub fn get_local_send_operation(
        &self,
        operation_id: &str,
    ) -> Result<Option<LocalSendOpRecord>> {
        self.conn
            .query_row(
                "SELECT operation_id, request_fingerprint, transfer_id, device_id, item_count, total_bytes, revision, state, created_at_unix, updated_at_unix
                 FROM local_send_operations WHERE operation_id = ?1",
                params![operation_id],
                |row| {
                    Ok(LocalSendOpRecord {
                        operation_id: row.get(0)?,
                        request_fingerprint: row.get(1)?,
                        transfer_id: row.get(2)?,
                        device_id: row.get(3)?,
                        item_count: row.get(4)?,
                        total_bytes: row.get::<_, i64>(5)?.max(0) as u64,
                        revision: row.get::<_, i64>(6)?.max(1) as u64,
                        state: row.get(7)?,
                        created_at_unix: row.get(8)?,
                        updated_at_unix: row.get(9)?,
                    })
                },
            )
            .optional()
            .map_err(map_db)
    }

    /// Persist a `send_local_files` operation atomically with idempotency checking.
    ///
    /// - Matching `operation_id` + `request_fingerprint` returns `Deduplicated`.
    /// - Matching `operation_id` + different fingerprint returns `Conflict`.
    pub fn create_or_get_local_send_operation(
        &self,
        record: &LocalSendOpRecord,
    ) -> Result<LocalSendOpOutcome> {
        let tx = self.conn.unchecked_transaction().map_err(map_db)?;
        let existing: Option<LocalSendOpRecord> = tx
            .query_row(
                "SELECT operation_id, request_fingerprint, transfer_id, device_id, item_count, total_bytes, revision, state, created_at_unix, updated_at_unix
                 FROM local_send_operations WHERE operation_id = ?1",
                params![record.operation_id],
                |row| {
                    Ok(LocalSendOpRecord {
                        operation_id: row.get(0)?,
                        request_fingerprint: row.get(1)?,
                        transfer_id: row.get(2)?,
                        device_id: row.get(3)?,
                        item_count: row.get(4)?,
                        total_bytes: row.get::<_, i64>(5)?.max(0) as u64,
                        revision: row.get::<_, i64>(6)?.max(1) as u64,
                        state: row.get(7)?,
                        created_at_unix: row.get(8)?,
                        updated_at_unix: row.get(9)?,
                    })
                },
            )
            .optional()
            .map_err(map_db)?;

        if let Some(found) = existing {
            tx.commit().map_err(map_db)?;
            if found.request_fingerprint == record.request_fingerprint {
                return Ok(LocalSendOpOutcome::Deduplicated(found));
            }
            return Ok(LocalSendOpOutcome::Conflict {
                existing_transfer_id: found.transfer_id,
            });
        }

        tx.execute(
            "INSERT INTO local_send_operations
             (operation_id, request_fingerprint, transfer_id, device_id, item_count, total_bytes, revision, state, created_at_unix, updated_at_unix)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                record.operation_id,
                record.request_fingerprint,
                record.transfer_id,
                record.device_id,
                record.item_count,
                record.total_bytes as i64,
                record.revision as i64,
                record.state,
                record.created_at_unix,
                record.updated_at_unix,
            ],
        )
        .map_err(map_db)?;
        tx.commit().map_err(map_db)?;
        Ok(LocalSendOpOutcome::Created(record.clone()))
    }

    /// A worker may hold a stale queue snapshot while the user cancels.
    pub fn claim_local_send(&self, operation_id: &str) -> Result<bool> {
        self.conn
            .execute(
                "UPDATE local_send_operations SET state = 'transferring', revision = revision + 1,
             updated_at_unix = ?2 WHERE operation_id = ?1 AND state = 'queued'",
                params![operation_id, now_unix()],
            )
            .map(|rows| rows == 1)
            .map_err(map_db)
    }

    pub fn cancel_local_send(&self, transfer_id: &str) -> Result<bool> {
        self.conn
            .execute(
                "UPDATE local_send_operations SET state = 'cancelled', revision = revision + 1,
             updated_at_unix = ?2 WHERE transfer_id = ?1 AND state IN ('queued','transferring')",
                params![transfer_id, now_unix()],
            )
            .map(|rows| rows == 1)
            .map_err(map_db)
    }

    /// Update the lifecycle state and revision of an existing `send_local_files` operation.
    pub fn update_local_send_state(&self, operation_id: &str, state: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE local_send_operations
                 SET state = ?2, revision = revision + 1, updated_at_unix = ?3
                 WHERE operation_id = ?1 AND state != 'cancelled'",
                params![operation_id, state, now_unix()],
            )
            .map_err(map_db)?;
        Ok(())
    }

    /// Persist the validated source paths of a queued `send_local_files` operation
    /// so the offline worker can resume sending after reconnect or agent restart.
    pub fn save_local_send_sources(&self, operation_id: &str, paths: &[String]) -> Result<()> {
        let json = serde_json::to_string(paths)
            .map_err(|e| ConnectError::Storage(format!("serialize sources: {e}")))?;
        self.conn
            .execute(
                "INSERT INTO local_send_sources (operation_id, paths_json)
                 VALUES (?1, ?2)
                 ON CONFLICT(operation_id) DO UPDATE SET paths_json = excluded.paths_json",
                params![operation_id, json],
            )
            .map_err(map_db)?;
        Ok(())
    }

    /// Restore a window's job list without passing file paths to the UI.
    pub fn active_local_sends(&self) -> Result<Vec<LocalSendOpRecord>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT operation_id FROM local_send_operations
             WHERE state IN ('queued','transferring') ORDER BY created_at_unix LIMIT 512",
            )
            .map_err(map_db)?;
        let ids = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(map_db)?;
        let mut jobs = Vec::new();
        for id in ids {
            if let Some(job) = self.get_local_send_operation(&id.map_err(map_db)?)? {
                jobs.push(job);
            }
        }
        Ok(jobs)
    }

    /// Return queued `send_local_files` operations along with their persisted source paths.
    pub fn list_queued_local_sends(&self) -> Result<Vec<(LocalSendOpRecord, Vec<String>)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT o.operation_id, o.request_fingerprint, o.transfer_id, o.device_id,
                        o.item_count, o.total_bytes, o.revision, o.state,
                        o.created_at_unix, o.updated_at_unix, s.paths_json
                 FROM local_send_operations o
                 INNER JOIN local_send_sources s ON s.operation_id = o.operation_id
                 WHERE o.state = 'queued'
                 ORDER BY o.created_at_unix ASC",
            )
            .map_err(map_db)?;
        let rows = stmt
            .query_map([], |row| {
                let rec = LocalSendOpRecord {
                    operation_id: row.get(0)?,
                    request_fingerprint: row.get(1)?,
                    transfer_id: row.get(2)?,
                    device_id: row.get(3)?,
                    item_count: row.get(4)?,
                    total_bytes: row.get::<_, i64>(5)?.max(0) as u64,
                    revision: row.get::<_, i64>(6)?.max(1) as u64,
                    state: row.get(7)?,
                    created_at_unix: row.get(8)?,
                    updated_at_unix: row.get(9)?,
                };
                let paths_json: String = row.get(10)?;
                Ok((rec, paths_json))
            })
            .map_err(map_db)?;
        let mut out = Vec::new();
        for r in rows {
            let (rec, json) = r.map_err(map_db)?;
            if let Ok(paths) = serde_json::from_str::<Vec<String>>(&json) {
                out.push((rec, paths));
            }
        }
        Ok(out)
    }
}

fn row_to_peer(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrustedPeerRecord> {
    let id_s: String = row.get(0)?;
    let name: String = row.get(1)?;
    let os_s: String = row.get(2)?;
    let fp_s: String = row.get(3)?;
    let paired_at_unix: i64 = row.get(4)?;
    let last_seen_unix: Option<i64> = row.get(5)?;
    let last_addr: Option<String> = row.get(6)?;
    let revoked_i: i64 = row.get(7)?;
    let device_id = DeviceId::parse(&id_s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let fingerprint = Fingerprint::parse(&fp_s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let os = serde_json::from_str::<DeviceOs>(&format!("\"{os_s}\"")).unwrap_or_default();
    Ok(TrustedPeerRecord {
        device_id,
        name,
        os,
        fingerprint,
        paired_at_unix,
        last_seen_unix,
        last_addr,
        revoked: revoked_i != 0,
    })
}

fn map_db(err: rusqlite::Error) -> ConnectError {
    ConnectError::Storage(err.to_string())
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_speed_survives_migration_and_reopen() {
        let store = Store::open_in_memory().unwrap();
        store.conn.execute("ALTER TABLE transfer_history DROP COLUMN bytes_per_sec", []).unwrap();
        store.conn.execute("INSERT INTO transfer_history VALUES ('old','peer','send',10,1,'ok',NULL,1)", []).unwrap();
        store.init_schema().unwrap();
        let mut row = store.list_history(1).unwrap().remove(0);
        assert_eq!(row.bytes_per_sec, None);
        row.transfer_id = "new".into();
        row.bytes_per_sec = Some(74_500_000);
        row.completed_at_unix = 2;
        store.record_transfer(&row).unwrap();
        store.init_schema().unwrap();
        let saved = store.list_history(2).unwrap();
        assert_eq!(saved[0].bytes_per_sec, Some(74_500_000));
        assert_eq!(saved[1].bytes_per_sec, None);
    }

    #[test]
    fn peer_permissions_revocation_and_journal() {
        let store = Store::open_in_memory().unwrap();
        let fp = Fingerprint::from_digest_bytes(&[0x33; 32]).unwrap();
        let id = fp.device_id();

        store
            .add_trusted_peer(&id, "Laptop", DeviceOs::Windows, &fp)
            .unwrap();
        assert!(store.is_trusted_fingerprint(&fp).unwrap());

        store
            .update_peer_endpoint(&id, "192.168.1.42:44551")
            .unwrap();
        assert_eq!(
            store.get_peer(&id).unwrap().unwrap().last_addr.as_deref(),
            Some("192.168.1.42:44551")
        );

        let policy = store.get_policy(&id).unwrap();
        assert_eq!(
            policy.decision(Capability::ClipboardReceive),
            PermissionDecision::Deny
        );
        assert_eq!(
            policy.decision(Capability::TransferReceive),
            PermissionDecision::Prompt
        );

        store
            .set_permission(&id, Capability::ClipboardReceive, PermissionDecision::Allow)
            .unwrap();
        assert_eq!(
            store
                .get_policy(&id)
                .unwrap()
                .decision(Capability::ClipboardReceive),
            PermissionDecision::Allow
        );

        store
            .upsert_journal_entry("tx1", 0, "video.mp4", 1000, 256, "video.mp4.ecpart")
            .unwrap();
        assert_eq!(store.journal_received_bytes("tx1", 0).unwrap(), Some(256));
        store.clear_journal("tx1").unwrap();
        assert_eq!(store.journal_received_bytes("tx1", 0).unwrap(), None);

        assert!(store.revoke_peer(&id).unwrap());
        assert!(!store.is_trusted_fingerprint(&fp).unwrap());
    }

    #[test]
    fn rename_and_receive_modes_are_per_peer() {
        let db = Store::open_in_memory().unwrap();
        let fp = Fingerprint::from_digest_bytes(&[0x14; 32]).unwrap();
        let id = fp.device_id();
        db.add_trusted_peer(&id, "Phone", DeviceOs::Android, &fp)
            .unwrap();
        db.rename_device(None, "  Office  ").unwrap();
        db.set_permission(&id, Capability::TransferReceive, PermissionDecision::Allow)
            .unwrap();
        db.rename_device(Some(&id), "Personal").unwrap();
        assert_eq!(
            db.get_setting("device_name").unwrap().as_deref(),
            Some("Office")
        );
        assert_eq!(db.get_peer(&id).unwrap().unwrap().name, "Personal");
        assert!(db.rename_device(Some(&id), " ").is_err());
        assert!(db.rename_device(None, &"x".repeat(65)).is_err());
        assert_eq!(
            db.get_policy(&id)
                .unwrap()
                .decision(Capability::TransferReceive),
            PermissionDecision::Allow
        );
        db.set_permission(&id, Capability::TransferReceive, PermissionDecision::Prompt)
            .unwrap();
        assert_eq!(
            db.get_policy(&id)
                .unwrap()
                .decision(Capability::TransferReceive),
            PermissionDecision::Prompt
        );
        assert!(db.is_trusted_fingerprint(&fp).unwrap());
    }

    #[test]
    fn cancellation_wins_against_stale_workers() {
        for running in [false, true] {
            let db = Store::open_in_memory().unwrap();
            let op = LocalSendOpRecord {
                operation_id: "op".into(),
                request_fingerprint: "request".into(),
                transfer_id: "tx".into(),
                device_id: "peer".into(),
                item_count: 1,
                total_bytes: 16,
                revision: 1,
                state: "queued".into(),
                created_at_unix: 1,
                updated_at_unix: 1,
            };
            db.create_or_get_local_send_operation(&op).unwrap();
            db.save_local_send_sources("op", &["test.txt".into()])
                .unwrap();
            if running {
                assert!(db.claim_local_send("op").unwrap());
            }
            assert_eq!(db.active_local_sends().unwrap().len(), 1);
            assert!(db.cancel_local_send("tx").unwrap());
            assert!(!db.cancel_local_send("tx").unwrap());
            assert!(!db.claim_local_send("op").unwrap());
            db.update_local_send_state("op", "completed").unwrap();
            assert_eq!(
                db.get_local_send_operation("op").unwrap().unwrap().state,
                "cancelled"
            );
            assert!(db.list_queued_local_sends().unwrap().is_empty());
            assert!(db.active_local_sends().unwrap().is_empty());
        }
    }

    #[test]
    fn local_send_operations_enforce_idempotency_and_conflict() {
        let store = Store::open_in_memory().unwrap();
        let rec = LocalSendOpRecord {
            operation_id: "op-63".into(),
            request_fingerprint: "fp-aaa".into(),
            transfer_id: "tx-91".into(),
            device_id: "0123456789abcdef0123".into(),
            item_count: 1,
            total_bytes: 128,
            revision: 1,
            state: "queued".into(),
            created_at_unix: 1000,
            updated_at_unix: 1000,
        };
        assert_eq!(
            store.create_or_get_local_send_operation(&rec).unwrap(),
            LocalSendOpOutcome::Created(rec.clone())
        );
        assert_eq!(
            store.create_or_get_local_send_operation(&rec).unwrap(),
            LocalSendOpOutcome::Deduplicated(rec.clone())
        );
        let mut conflicting = rec.clone();
        conflicting.request_fingerprint = "fp-bbb".into();
        assert_eq!(
            store
                .create_or_get_local_send_operation(&conflicting)
                .unwrap(),
            LocalSendOpOutcome::Conflict {
                existing_transfer_id: "tx-91".into()
            }
        );
        assert_eq!(store.get_local_send_operation("op-63").unwrap(), Some(rec));
        store.update_local_send_state("op-63", "completed").unwrap();
        let updated = store.get_local_send_operation("op-63").unwrap().unwrap();
        assert_eq!(updated.state, "completed");
        assert_eq!(updated.revision, 2);
    }
}
