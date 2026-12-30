//! Strict relative-path normalization and manifest validation for EasyDrop.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use connect_core::{ConnectError, Result};
use connect_protocol::TransferItem;
use unicode_normalization::UnicodeNormalization;

/// Max items allowed in a single transfer manifest.
pub const MAX_MANIFEST_ITEMS: usize = 50_000;

/// Max aggregate transfer size (1 TiB sanity cap).
pub const MAX_TRANSFER_BYTES: u64 = 1_u64 << 40;

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validate a relative transfer path and return its Unicode NFC form.
///
/// Rejects absolute paths, UNC/device paths, drive letters, backslashes, `..`, `.`,
/// empty segments, control characters, alternate data streams (`:`), trailing dots/spaces,
/// and Windows reserved device names.
pub fn validate_relative_path(raw: &str) -> Result<String> {
    if raw.is_empty() {
        return Err(ConnectError::UnsafePath("empty path".into()));
    }
    if raw.len() > 1024 {
        return Err(ConnectError::UnsafePath("path exceeds max length".into()));
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(ConnectError::UnsafePath(format!("absolute path: {raw}")));
    }
    if raw.contains('\\') {
        return Err(ConnectError::UnsafePath(format!(
            "backslash not allowed on wire: {raw}"
        )));
    }
    if raw.contains(':') {
        return Err(ConnectError::UnsafePath(format!(
            "drive letter or ADS not allowed: {raw}"
        )));
    }
    if raw.chars().any(|c| c.is_control() || c == '\0') {
        return Err(ConnectError::UnsafePath("control character in path".into()));
    }

    let nfc: String = raw.nfc().collect();
    let mut normalized_parts = Vec::new();
    for seg in nfc.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(ConnectError::UnsafePath(format!(
                "invalid path segment in: {raw}"
            )));
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(ConnectError::UnsafePath(format!(
                "trailing dot or space in segment: {seg}"
            )));
        }
        if seg
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(ConnectError::UnsafePath(format!(
                "illegal filename character in segment: {seg}"
            )));
        }
        let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
        if WINDOWS_RESERVED.contains(&stem.as_str()) {
            return Err(ConnectError::UnsafePath(format!(
                "Windows reserved device name: {seg}"
            )));
        }
        normalized_parts.push(seg);
    }

    Ok(normalized_parts.join("/"))
}

/// Validate an entire manifest: paths, item limits, total byte overflow, and case-folded collisions.
pub fn validate_manifest(
    items: &[TransferItem],
    max_items: usize,
    max_total_bytes: u64,
) -> Result<u64> {
    if items.is_empty() {
        return Err(ConnectError::Protocol("empty transfer manifest".into()));
    }
    if items.len() > max_items {
        return Err(ConnectError::QuotaExceeded(format!(
            "manifest has {} items > max {max_items}",
            items.len()
        )));
    }

    let mut seen_folded = HashSet::with_capacity(items.len());
    let mut total_bytes: u64 = 0;

    for item in items {
        let normalized = validate_relative_path(&item.path)?;
        let folded = normalized.to_lowercase();
        if !seen_folded.insert(folded) {
            return Err(ConnectError::UnsafePath(format!(
                "duplicate or case-colliding path: {normalized}"
            )));
        }
        if !item.dir {
            total_bytes = total_bytes
                .checked_add(item.size)
                .ok_or_else(|| ConnectError::QuotaExceeded("transfer size overflow".into()))?;
            if total_bytes > max_total_bytes {
                return Err(ConnectError::QuotaExceeded(format!(
                    "transfer size {total_bytes} exceeds quota {max_total_bytes}"
                )));
            }
        }
    }

    Ok(total_bytes)
}

/// Pick a collision-free destination path under `dir` (numbering `name (2).ext`, case-insensitive).
pub fn unique_destination_path(dir: &Path, rel_path: &str) -> PathBuf {
    let candidate = dir.join(rel_path);
    if !candidate.exists() {
        return candidate;
    }
    let parent = candidate.parent().unwrap_or(dir);
    let file_name = candidate
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let (stem, ext) = split_stem_ext(&file_name);
    for idx in 2..10_000 {
        let numbered = if ext.is_empty() {
            format!("{stem} ({idx})")
        } else {
            format!("{stem} ({idx}).{ext}")
        };
        let next = parent.join(numbered);
        if !next.exists() {
            return next;
        }
    }
    parent.join(format!("{file_name}.new"))
}

/// Build validated manifest items from local files/directories without following symlinks.
pub fn collect_sources(paths: &[PathBuf]) -> Result<(Vec<TransferItem>, Vec<Option<PathBuf>>)> {
    let mut items = Vec::new();
    let mut sources = Vec::new();
    let mut used = HashSet::new();

    for path in paths {
        let raw_name = path
            .file_name()
            .ok_or_else(|| {
                ConnectError::UnsafePath(format!("path has no name: {}", path.display()))
            })?
            .to_string_lossy()
            .to_string();
        let mut chosen = raw_name.clone();
        let mut counter = 2usize;
        while !used.insert(chosen.to_lowercase()) {
            let (stem, ext) = split_stem_ext(&raw_name);
            chosen = if ext.is_empty() {
                format!("{stem} ({counter})")
            } else {
                format!("{stem} ({counter}).{ext}")
            };
            counter += 1;
        }
        walk_source(path, &chosen, &mut items, &mut sources)?;
    }

    if items.is_empty() {
        return Err(ConnectError::Protocol(
            "no regular files or directories to send".into(),
        ));
    }
    Ok((items, sources))
}

fn walk_source(
    path: &Path,
    rel: &str,
    items: &mut Vec<TransferItem>,
    sources: &mut Vec<Option<PathBuf>>,
) -> Result<()> {
    let rel_nfc = validate_relative_path(rel)?;
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        // Skip symlinks rather than following them out of the selected folder.
        return Ok(());
    }
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);

    if meta.is_dir() {
        let mut children: Vec<_> = std::fs::read_dir(path)?.filter_map(|e| e.ok()).collect();
        children.sort_by_key(|e| e.file_name());
        if children.is_empty() {
            items.push(TransferItem {
                path: rel_nfc,
                size: 0,
                dir: true,
                mtime_ms,
            });
            sources.push(None);
        } else {
            for entry in children {
                let child_name = entry.file_name().to_string_lossy().to_string();
                let child_rel = format!("{rel_nfc}/{child_name}");
                walk_source(&entry.path(), &child_rel, items, sources)?;
            }
        }
    } else if meta.is_file() {
        items.push(TransferItem {
            path: rel_nfc,
            size: meta.len(),
            dir: false,
            mtime_ms,
        });
        sources.push(Some(path.to_path_buf()));
    }
    Ok(())
}

fn split_stem_ext(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_paths() {
        for bad in [
            "",
            "/etc/passwd",
            "\\windows\\system32",
            "C:/secret.txt",
            "foo/bar:stream",
            "../escape.txt",
            "sub/../../escape.txt",
            "sub/./file.txt",
            "sub//file.txt",
            "CON",
            "sub/nul.txt",
            "COM1.log",
            "badname.",
            "badname ",
            "bad<name>.txt",
            "ctrl\u{0001}.txt",
        ] {
            assert!(
                validate_relative_path(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
        assert_eq!(
            validate_relative_path("docs/report-2026.pdf").unwrap(),
            "docs/report-2026.pdf"
        );
    }

    #[test]
    fn detects_case_colliding_manifest_items() {
        let items = vec![
            TransferItem {
                path: "Photos/A.JPG".into(),
                size: 10,
                dir: false,
                mtime_ms: None,
            },
            TransferItem {
                path: "photos/a.jpg".into(),
                size: 20,
                dir: false,
                mtime_ms: None,
            },
        ];
        assert!(validate_manifest(&items, 100, 1024).is_err());
    }
}
