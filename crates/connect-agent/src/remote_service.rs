//! Authorized opaque-ID remote browsing and transfer lifecycle service (CN-03/04).
//!
//! Never exposes raw host paths in IPC DTOs, never follows symlinks or parent
//! traversal, caps previews at `MAX_PREVIEW_BYTES`, and binds resumed transfers
//! to `(peer_id, grant_id, expected_sha256)` so revocation blocks completion/resume.
//!
//! Digest note (EasySystem 1.0): active v1 transfers in `connect-transfer` and
//! `connect-protocol::TransferDone` standardize on lowercase **BLAKE3** hex digests.
//! Reconcile this post-1.0 scaffold's digest field name before enabling remote browsing.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use connect_ipc::{IpcResponse, RemoteEntryDto, RemoteRootDto, TransferStateDto};

pub const MAX_PREVIEW_BYTES: usize = 64 * 1024;
const MAX_PAGE_LIMIT: usize = 500;

#[derive(Clone, Debug)]
struct SharedRoot {
    root_id: String,
    label: String,
    canonical_path: PathBuf,
    writable: bool,
    deletable: bool,
}

#[derive(Clone, Debug)]
struct TransferRecord {
    transfer_id: String,
    peer_id: String,
    grant_id: String,
    expected_sha256: Option<String>,
    total_bytes: u64,
    bytes_done: u64,
    state: TransferStateDto,
    verified: bool,
    error: Option<String>,
}

#[derive(Default)]
pub struct RemoteService {
    roots: BTreeMap<String, SharedRoot>,
    /// Opaque item_id -> (root_id, canonical relative path).
    items: BTreeMap<String, (String, PathBuf)>,
    item_to_id: BTreeMap<(String, PathBuf), String>,
    transfers: BTreeMap<String, TransferRecord>,
    next_item: u64,
    next_transfer: u64,
}

impl RemoteService {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(dead_code)]
    pub fn register_root(
        &mut self,
        root_id: impl Into<String>,
        label: impl Into<String>,
        path: &Path,
        writable: bool,
        deletable: bool,
    ) -> std::io::Result<()> {
        let root_id = root_id.into();
        let canonical_path = fs::canonicalize(path)?;
        self.roots.insert(
            root_id.clone(),
            SharedRoot {
                root_id,
                label: label.into(),
                canonical_path,
                writable,
                deletable,
            },
        );
        Ok(())
    }

    pub fn list_roots(&self) -> Vec<RemoteRootDto> {
        self.roots
            .values()
            .map(|r| RemoteRootDto {
                root_id: r.root_id.clone(),
                label: r.label.clone(),
                writable: r.writable,
                deletable: r.deletable,
            })
            .collect()
    }

    fn intern_item(&mut self, root_id: &str, rel: PathBuf) -> String {
        let key = (root_id.to_string(), rel.clone());
        if let Some(id) = self.item_to_id.get(&key) {
            return id.clone();
        }
        self.next_item += 1;
        let id = format!("it-{:012x}", self.next_item);
        self.item_to_id.insert(key, id.clone());
        self.items.insert(id.clone(), (root_id.to_string(), rel));
        id
    }

    fn resolve_item(&self, root_id: &str, item_id: &str) -> Result<PathBuf, String> {
        let root = self
            .roots
            .get(root_id)
            .ok_or_else(|| "unknown shared root".to_string())?;
        let (stored_root, rel) = self
            .items
            .get(item_id)
            .ok_or_else(|| "unknown remote item".to_string())?;
        if stored_root != root_id {
            return Err("item does not belong to requested root".into());
        }
        let joined = root.canonical_path.join(rel);
        let canonical = fs::canonicalize(&joined).map_err(|e| e.to_string())?;
        if !canonical.starts_with(&root.canonical_path) {
            return Err("path escapes shared root".into());
        }
        Ok(canonical)
    }

    pub fn list_page(
        &mut self,
        root_id: &str,
        parent_id: Option<&str>,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<RemoteEntryDto>, Option<String>), String> {
        let (root_canonical, parent_rel) = match parent_id {
            None => {
                let root = self
                    .roots
                    .get(root_id)
                    .ok_or_else(|| "unknown shared root".to_string())?;
                (root.canonical_path.clone(), PathBuf::new())
            }
            Some(pid) => {
                let root_canonical = self
                    .roots
                    .get(root_id)
                    .ok_or_else(|| "unknown shared root".to_string())?
                    .canonical_path
                    .clone();
                let (stored_root, rel) = self
                    .items
                    .get(pid)
                    .cloned()
                    .ok_or_else(|| "unknown parent item".to_string())?;
                if stored_root != root_id {
                    return Err("parent does not belong to requested root".into());
                }
                (root_canonical, rel)
            }
        };
        let dir = fs::canonicalize(root_canonical.join(&parent_rel)).map_err(|e| e.to_string())?;
        if !dir.starts_with(&root_canonical) {
            return Err("parent escapes shared root".into());
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            // Never expose symlinks or reparse points across the remote boundary.
            if meta.file_type().is_symlink() {
                continue;
            }
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            names.push((name, meta));
        }
        names.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });

        let start = match cursor {
            None => 0,
            Some(c) => names
                .iter()
                .position(|(n, _)| n.as_str() > c)
                .unwrap_or(names.len()),
        };
        let cap = (limit as usize).clamp(1, MAX_PAGE_LIMIT);
        let page = &names[start..(start + cap).min(names.len())];
        let mut out = Vec::with_capacity(page.len());
        for (name, meta) in page {
            let rel = parent_rel.join(name);
            let item_id = self.intern_item(root_id, rel);
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64);
            out.push(RemoteEntryDto {
                item_id,
                name: name.clone(),
                is_dir: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { meta.len() },
                modified_ms,
            });
        }
        let next_cursor = if start + cap < names.len() {
            page.last().map(|(n, _)| n.clone())
        } else {
            None
        };
        Ok((out, next_cursor))
    }

    pub fn stat_item(&self, root_id: &str, item_id: &str) -> Result<RemoteEntryDto, String> {
        let abs = self.resolve_item(root_id, item_id)?;
        let meta = fs::symlink_metadata(&abs).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Err("symlinks are not accessible".into());
        }
        let name = abs
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        Ok(RemoteEntryDto {
            item_id: item_id.to_string(),
            name,
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified_ms,
        })
    }

    pub fn preview_item(
        &self,
        root_id: &str,
        item_id: &str,
        max_bytes: u32,
    ) -> Result<IpcResponse, String> {
        let abs = self.resolve_item(root_id, item_id)?;
        let meta = fs::symlink_metadata(&abs).map_err(|e| e.to_string())?;
        if meta.is_dir() || meta.file_type().is_symlink() {
            return Err("preview requires a regular file".into());
        }
        let cap = (max_bytes as usize).clamp(1, MAX_PREVIEW_BYTES);
        let mut buf = Vec::new();
        fs::File::open(&abs)
            .map_err(|e| e.to_string())?
            .take((cap + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        let truncated = buf.len() > cap;
        if truncated {
            buf.truncate(cap);
        }
        Ok(IpcResponse::RemotePreview {
            device_id: String::new(),
            root_id: root_id.to_string(),
            item_id: item_id.to_string(),
            mime_type: "application/octet-stream".into(),
            data_base64: encode_base64(&buf),
            truncated,
        })
    }

    pub fn offer_transfer(
        &mut self,
        peer_id: String,
        grant_id: String,
        expected_size: u64,
        expected_sha256: Option<String>,
    ) -> String {
        self.next_transfer += 1;
        let transfer_id = format!("tx-{:012x}", self.next_transfer);
        self.transfers.insert(
            transfer_id.clone(),
            TransferRecord {
                transfer_id: transfer_id.clone(),
                peer_id,
                grant_id,
                expected_sha256,
                total_bytes: expected_size,
                bytes_done: 0,
                state: TransferStateDto::Offered,
                verified: false,
                error: None,
            },
        );
        transfer_id
    }

    pub fn accept_transfer(&mut self, transfer_id: &str) -> IpcResponse {
        match self.transfers.get_mut(transfer_id) {
            Some(tx) if matches!(tx.state, TransferStateDto::Offered) => {
                tx.state = TransferStateDto::Accepted;
                to_progress(tx)
            }
            Some(_) => IpcResponse::Error {
                message: "transfer cannot be accepted in its current state".into(),
            },
            None => IpcResponse::Error {
                message: "unknown transfer_id".into(),
            },
        }
    }

    pub fn cancel_transfer(&mut self, transfer_id: &str) -> IpcResponse {
        match self.transfers.get_mut(transfer_id) {
            Some(tx) => {
                tx.state = TransferStateDto::Cancelled;
                to_progress(tx)
            }
            None => IpcResponse::Error {
                message: "unknown transfer_id".into(),
            },
        }
    }

    pub fn resume_transfer(
        &mut self,
        transfer_id: &str,
        peer_id: &str,
        grant_id: &str,
        expected_sha256: &str,
        peer_still_permitted: bool,
    ) -> IpcResponse {
        let Some(tx) = self.transfers.get_mut(transfer_id) else {
            return IpcResponse::Error {
                message: "unknown transfer_id".into(),
            };
        };
        if !peer_still_permitted {
            tx.state = TransferStateDto::Revoked;
            tx.error = Some("peer access was revoked".into());
            return to_progress(tx);
        }
        if tx.peer_id != peer_id || tx.grant_id != grant_id {
            return IpcResponse::Error {
                message: "resume binding does not match peer or grant".into(),
            };
        }
        if tx
            .expected_sha256
            .as_deref()
            .is_some_and(|h| !h.eq_ignore_ascii_case(expected_sha256))
        {
            return IpcResponse::Error {
                message: "resume content digest mismatch".into(),
            };
        }
        if matches!(tx.state, TransferStateDto::Revoked) {
            return IpcResponse::Error {
                message: "revoked transfer cannot resume".into(),
            };
        }
        tx.state = TransferStateDto::Running;
        to_progress(tx)
    }

    pub fn transfer_status(&self, transfer_id: &str) -> IpcResponse {
        match self.transfers.get(transfer_id) {
            Some(tx) => to_progress(tx),
            None => IpcResponse::Error {
                message: "unknown transfer_id".into(),
            },
        }
    }
}

fn to_progress(tx: &TransferRecord) -> IpcResponse {
    IpcResponse::TransferProgress {
        transfer_id: tx.transfer_id.clone(),
        state: tx.state.clone(),
        bytes_done: tx.bytes_done,
        total_bytes: tx.total_bytes,
        verified: tx.verified,
        error: tx.error.clone(),
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 {
            chunk[1] as usize
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            chunk[2] as usize
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) & 0x3f] as char);
        out.push(TABLE[(n >> 12) & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_pages_with_opaque_ids_and_revocation_blocks_transfer_resume() {
        let dir = std::env::temp_dir().join(format!("ec-remote-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("alpha.txt"), b"hello remote").unwrap();
        fs::write(dir.join("beta.txt"), b"second file").unwrap();

        let mut svc = RemoteService::new();
        svc.register_root("r1", "Shared", &dir, false, false)
            .unwrap();
        assert_eq!(svc.list_roots().len(), 1);

        let (p1, cur) = svc.list_page("r1", None, None, 1).unwrap();
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0].name, "alpha.txt");
        assert!(cur.is_some());
        let (p2, cur2) = svc.list_page("r1", None, cur.as_deref(), 1).unwrap();
        assert_eq!(p2[0].name, "beta.txt");
        assert!(cur2.is_none());

        let preview = svc.preview_item("r1", &p1[0].item_id, 64).unwrap();
        assert!(matches!(
            preview,
            IpcResponse::RemotePreview { data_base64, truncated: false, .. }
                if data_base64 == "aGVsbG8gcmVtb3Rl"
        ));

        let tx_id = svc.offer_transfer("peer-a".into(), "grant-1".into(), 12, Some("aa".into()));
        assert!(matches!(
            svc.accept_transfer(&tx_id),
            IpcResponse::TransferProgress {
                state: TransferStateDto::Accepted,
                ..
            }
        ));
        assert!(matches!(
            svc.resume_transfer(&tx_id, "peer-a", "grant-1", "bb", true),
            IpcResponse::Error { .. }
        ));
        assert!(matches!(
            svc.resume_transfer(&tx_id, "peer-a", "grant-1", "aa", false),
            IpcResponse::TransferProgress {
                state: TransferStateDto::Revoked,
                ..
            }
        ));
        let _ = fs::remove_dir_all(&dir);
    }
}
