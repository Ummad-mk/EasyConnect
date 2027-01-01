//! Staging files, chunked BLAKE3 hashing, disk-space checks, and atomic finalization.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use connect_core::{ConnectError, Result};

/// Streaming transfer chunk size (512 KiB) — optimal balance between syscall efficiency
/// and pipelined double-buffer latency on both desktop and mobile flash storage.
pub const CHUNK_SIZE: usize = 512 << 10;

/// Suffix for partial staging files.
pub const STAGING_SUFFIX: &str = ".ecpart";

/// Compute the isolated staging directory root for a transfer.
pub fn staging_dir_for(dest_root: &Path, transfer_id: &str) -> PathBuf {
    let safe_id: String = transfer_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    dest_root.join(format!(".easyconnect-staging-{safe_id}"))
}

/// Remove an empty staging directory tree left behind after transfer finalization.
pub fn cleanup_staging_dir(dest_root: &Path, transfer_id: &str) {
    let dir = staging_dir_for(dest_root, transfer_id);
    if dir.exists() {
        let _ = remove_empty_dirs(&dir);
    }
}

fn remove_empty_dirs(dir: &Path) -> std::io::Result<()> {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let _ = remove_empty_dirs(&path);
            }
        }
    }
    std::fs::remove_dir(dir)
}

/// Compute the isolated staging path for an item within a transfer.
pub fn staging_path_for(dest_root: &Path, transfer_id: &str, rel_path: &str) -> PathBuf {
    staging_dir_for(dest_root, transfer_id).join(format!("{rel_path}{STAGING_SUFFIX}"))
}

/// Compute lowercase BLAKE3 hex digest for an in-memory byte slice.
pub fn blake3_hex(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}

/// Compute lowercase BLAKE3 hex digest by streaming the file in bounded chunks.
pub fn blake3_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Verify BLAKE3 digest of `staging` and atomically move it to `final_dest`.
/// Removes `staging` if integrity verification fails.
pub fn finalize_verified_file(
    staging: &Path,
    final_dest: &Path,
    expected_blake3: &str,
) -> Result<()> {
    let actual = blake3_file(staging)?;
    if !actual.eq_ignore_ascii_case(expected_blake3) {
        let _ = std::fs::remove_file(staging);
        return Err(ConnectError::IntegrityMismatch {
            path: final_dest.display().to_string(),
        });
    }
    if let Some(parent) = final_dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(staging, final_dest)?;
    Ok(())
}

/// Best-effort available disk space probe (bytes) for the volume containing `dir`.
#[cfg(target_os = "windows")]
pub fn available_disk_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    let probe = if dir.exists() {
        dir
    } else {
        dir.parent().unwrap_or(dir)
    };
    let mut wide: Vec<u16> = probe.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free_avail = 0u64;
    let ok =
        unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free_avail), None, None) };
    if ok.is_ok() { Some(free_avail) } else { None }
}

#[cfg(not(target_os = "windows"))]
pub fn available_disk_bytes(_dir: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finalize_rejects_corrupt_hash_and_removes_staging() {
        let dir = tempfile::tempdir().unwrap();
        let stage = staging_path_for(dir.path(), "tx-1", "hello.txt");
        std::fs::create_dir_all(stage.parent().unwrap()).unwrap();
        std::fs::write(&stage, b"corrupted bytes").unwrap();

        let dest = dir.path().join("hello.txt");
        let err = finalize_verified_file(&stage, &dest, &"0".repeat(64)).unwrap_err();
        assert!(matches!(err, ConnectError::IntegrityMismatch { .. }));
        assert!(!stage.exists());
        assert!(!dest.exists());
    }

    #[test]
    fn finalize_moves_valid_file_including_zero_byte() {
        let dir = tempfile::tempdir().unwrap();
        let stage = staging_path_for(dir.path(), "tx-2", "empty.txt");
        std::fs::create_dir_all(stage.parent().unwrap()).unwrap();
        std::fs::write(&stage, b"").unwrap();
        let expected = blake3_file(&stage).unwrap();

        let dest = dir.path().join("empty.txt");
        finalize_verified_file(&stage, &dest, &expected).unwrap();
        assert!(dest.exists());
        assert!(!stage.exists());
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 0);
    }
}
