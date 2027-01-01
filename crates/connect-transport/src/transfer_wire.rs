//! Streaming EasyDrop file transfer over QUIC unidirectional streams with resume and BLAKE3 verification.

use std::path::{Path, PathBuf};
use std::time::Instant;

use connect_core::{ConnectError, Fingerprint, Result};
use connect_protocol::{
    FileHeader, MAX_CONTROL_FRAME, MAX_FRAME, Message, TransferAccept, TransferDone, TransferItem,
    TransferOffer, TransferOutcome, TransferReject, read_frame, write_frame,
};
use connect_transfer::{
    CHUNK_SIZE, MAX_MANIFEST_ITEMS, MAX_TRANSFER_BYTES, available_disk_bytes, cleanup_staging_dir,
    finalize_verified_file, staging_path_for, unique_destination_path, validate_manifest,
    validate_relative_path,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Privacy-safe stage timing metrics for an outgoing EasyDrop transfer (no names or paths).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransferTimings {
    pub bytes_sent: u64,
    pub resumed_bytes: u64,
    pub offer_ms: u128,
    pub first_byte_ms: Option<u128>,
    pub last_byte_ms: u128,
    pub total_ms: u128,
}

/// Send validated source items over an authenticated QUIC connection.
pub async fn send_transfer(
    conn: &quinn::Connection,
    transfer_id: &str,
    items: &[TransferItem],
    sources: &[Option<PathBuf>],
) -> Result<()> {
    let _timings = send_transfer_timed(conn, transfer_id, items, sources).await?;
    Ok(())
}

/// Send validated source items with single-pass streaming BLAKE3 hashing and stage timings.
///
/// For fresh files (`offset == 0`), bytes are hashed directly as they stream onto the QUIC
/// stream (no second disk read). When resuming (`offset > 0`), only the existing prefix is
/// hashed first before continuing the single-pass stream hash to EOF.
pub async fn send_transfer_timed(
    conn: &quinn::Connection,
    transfer_id: &str,
    items: &[TransferItem],
    sources: &[Option<PathBuf>],
) -> Result<TransferTimings> {
    let start = Instant::now();
    let total_bytes = validate_manifest(items, MAX_MANIFEST_ITEMS, MAX_TRANSFER_BYTES)?;
    let (mut ctrl_send, mut ctrl_recv) = conn
        .open_bi()
        .await
        .map_err(|e| ConnectError::Transport(format!("open transfer control: {e}")))?;

    let offer = Message::TransferOffer(TransferOffer {
        transfer_id: transfer_id.to_string(),
        items: items.to_vec(),
        total_bytes,
        expires_at_unix: now_unix() + 180,
    });
    write_frame(&mut ctrl_send, &offer, MAX_FRAME).await?;

    let accept = match read_frame::<_, Message>(&mut ctrl_recv, MAX_CONTROL_FRAME).await? {
        Message::TransferAccept(a) => a,
        Message::TransferReject(r) => {
            return Err(ConnectError::Transport(format!(
                "transfer rejected: {}",
                r.reason
            )));
        }
        other => {
            return Err(ConnectError::Protocol(format!(
                "unexpected transfer reply: {other:?}"
            )));
        }
    };
    let offer_ms = start.elapsed().as_millis();

    let mut hashes = Vec::with_capacity(items.len());
    let mut bytes_sent = 0u64;
    let mut resumed_bytes = 0u64;
    let mut first_byte_ms: Option<u128> = None;

    for (idx, item) in items.iter().enumerate() {
        if item.dir {
            hashes.push(String::new());
            continue;
        }
        let src_path = sources
            .get(idx)
            .and_then(|o| o.as_ref())
            .ok_or_else(|| ConnectError::Protocol("missing source path for file item".into()))?;
        let resume_offset = accept.resume_offsets.get(idx).copied().unwrap_or(0);
        let offset = resume_offset.min(item.size);
        resumed_bytes = resumed_bytes.saturating_add(offset);

        let mut stream = conn
            .open_uni()
            .await
            .map_err(|e| ConnectError::Transport(format!("open file stream: {e}")))?;
        let hdr = FileHeader {
            transfer_id: transfer_id.to_string(),
            item_index: idx as u32,
            offset,
        };
        write_frame(&mut stream, &hdr, MAX_CONTROL_FRAME).await?;

        let mut file = tokio::fs::File::open(src_path).await?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; CHUNK_SIZE];

        // On resume, fold the already-present prefix into the BLAKE3 digest in one sequential pass.
        if offset > 0 {
            let mut remaining = offset;
            while remaining > 0 {
                let to_read = (remaining as usize).min(buf.len());
                let n = file.read(&mut buf[..to_read]).await?;
                if n == 0 {
                    return Err(ConnectError::Protocol(
                        "source file truncated during resume".into(),
                    ));
                }
                hasher.update(&buf[..n]);
                remaining -= n as u64;
            }
        }

        // Single-pass stream + hash from `offset` to EOF.
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            stream
                .write_all(&buf[..n])
                .await
                .map_err(|e| ConnectError::Transport(format!("stream write: {e}")))?;
            if first_byte_ms.is_none() {
                first_byte_ms = Some(start.elapsed().as_millis());
            }
            bytes_sent = bytes_sent.saturating_add(n as u64);
        }
        stream
            .finish()
            .map_err(|e| ConnectError::Transport(format!("stream finish: {e}")))?;

        hashes.push(hasher.finalize().to_hex().to_string());
    }
    let last_byte_ms = start.elapsed().as_millis();

    let done = Message::TransferDone(TransferDone {
        transfer_id: transfer_id.to_string(),
        blake3_hashes: hashes,
    });
    write_frame(&mut ctrl_send, &done, MAX_FRAME).await?;
    let _ = ctrl_send.finish();

    match read_frame::<_, Message>(&mut ctrl_recv, MAX_CONTROL_FRAME).await? {
        Message::TransferOutcome(out) if out.ok => {
            let timings = TransferTimings {
                bytes_sent,
                resumed_bytes,
                offer_ms,
                first_byte_ms,
                last_byte_ms,
                total_ms: start.elapsed().as_millis(),
            };
            tracing::info!(
                target: "easydrop_perf",
                bytes_sent = timings.bytes_sent,
                resumed_bytes = timings.resumed_bytes,
                offer_ms = timings.offer_ms,
                first_byte_ms = ?timings.first_byte_ms,
                last_byte_ms = timings.last_byte_ms,
                total_ms = timings.total_ms,
                "transfer complete"
            );
            Ok(timings)
        }
        Message::TransferOutcome(out) => Err(ConnectError::Transport(
            out.error
                .unwrap_or_else(|| "receiver rejected transfer".into()),
        )),
        other => Err(ConnectError::Protocol(format!(
            "unexpected transfer outcome: {other:?}"
        ))),
    }
}

/// Receive a transfer offer, validate paths & quota, support `.ecpart` resume, verify BLAKE3, and finalize.
pub async fn receive_transfer<F>(
    conn: &quinn::Connection,
    _sender_fp: &Fingerprint,
    dest_root: &Path,
    approve: F,
) -> Result<(String, u64, usize)>
where
    F: FnOnce(&TransferOffer) -> bool,
{
    let (ctrl_send, mut ctrl_recv) = conn
        .accept_bi()
        .await
        .map_err(|e| ConnectError::Transport(format!("accept transfer control: {e}")))?;

    let offer = match read_frame::<_, Message>(&mut ctrl_recv, MAX_FRAME).await? {
        Message::TransferOffer(o) => o,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected TransferOffer, got {other:?}"
            )));
        }
    };

    receive_transfer_offer(conn, ctrl_send, ctrl_recv, offer, dest_root, approve).await
}

/// Process an already-read [`TransferOffer`] on an accepted bidirectional control stream.
pub async fn receive_transfer_offer<F>(
    conn: &quinn::Connection,
    mut ctrl_send: quinn::SendStream,
    mut ctrl_recv: quinn::RecvStream,
    offer: TransferOffer,
    dest_root: &Path,
    approve: F,
) -> Result<(String, u64, usize)>
where
    F: FnOnce(&TransferOffer) -> bool,
{
    let total_bytes = match validate_manifest(&offer.items, MAX_MANIFEST_ITEMS, MAX_TRANSFER_BYTES)
    {
        Ok(b) => b,
        Err(e) => {
            let _ = write_frame(
                &mut ctrl_send,
                &Message::TransferReject(TransferReject {
                    transfer_id: offer.transfer_id.clone(),
                    reason: e.to_string(),
                }),
                MAX_CONTROL_FRAME,
            )
            .await;
            let _ = ctrl_send.finish();
            return Err(e);
        }
    };

    if let Some(avail) = available_disk_bytes(dest_root)
        && avail < total_bytes
    {
        let err = ConnectError::InsufficientSpace {
            needed: total_bytes,
            available: avail,
        };
        let _ = write_frame(
            &mut ctrl_send,
            &Message::TransferReject(TransferReject {
                transfer_id: offer.transfer_id.clone(),
                reason: err.to_string(),
            }),
            MAX_CONTROL_FRAME,
        )
        .await;
        let _ = ctrl_send.finish();
        return Err(err);
    }

    if !approve(&offer) {
        let _ = write_frame(
            &mut ctrl_send,
            &Message::TransferReject(TransferReject {
                transfer_id: offer.transfer_id.clone(),
                reason: "declined".into(),
            }),
            MAX_CONTROL_FRAME,
        )
        .await;
        let _ = ctrl_send.finish();
        return Err(ConnectError::Cancelled);
    }

    let mut resume_offsets = Vec::with_capacity(offer.items.len());
    let mut expected_files = 0usize;
    for item in &offer.items {
        if item.dir {
            resume_offsets.push(0);
        } else {
            expected_files += 1;
            let rel = validate_relative_path(&item.path)?;
            let stage = staging_path_for(dest_root, &offer.transfer_id, &rel);
            let existing = std::fs::metadata(&stage)
                .map(|m| m.len().min(item.size))
                .unwrap_or(0);
            resume_offsets.push(existing);
        }
    }

    write_frame(
        &mut ctrl_send,
        &Message::TransferAccept(TransferAccept {
            transfer_id: offer.transfer_id.clone(),
            resume_offsets,
        }),
        MAX_CONTROL_FRAME,
    )
    .await?;

    // Accept each unidirectional file stream.
    for _ in 0..expected_files {
        let mut recv = conn
            .accept_uni()
            .await
            .map_err(|e| ConnectError::Transport(format!("accept file stream: {e}")))?;
        let hdr: FileHeader = read_frame(&mut recv, MAX_CONTROL_FRAME).await?;
        if hdr.transfer_id != offer.transfer_id {
            return Err(ConnectError::Protocol("mismatched transfer_id".into()));
        }
        let item = offer
            .items
            .get(hdr.item_index as usize)
            .ok_or_else(|| ConnectError::Protocol("invalid item index".into()))?;
        if item.dir {
            return Err(ConnectError::Protocol(
                "file stream targets directory".into(),
            ));
        }
        let rel = validate_relative_path(&item.path)?;
        let stage = staging_path_for(dest_root, &offer.transfer_id, &rel);
        if let Some(parent) = stage.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&stage)
            .await?;
        if hdr.offset > 0 {
            file.seek(std::io::SeekFrom::Start(hdr.offset)).await?;
        } else {
            file.set_len(0).await?;
        }

        let mut received = hdr.offset;
        let mut buf = vec![0u8; CHUNK_SIZE];
        loop {
            let n = recv
                .read(&mut buf)
                .await
                .map_err(|e| ConnectError::Transport(format!("stream read: {e}")))?
                .unwrap_or(0);
            if n == 0 {
                break;
            }
            received = received.saturating_add(n as u64);
            if received > item.size {
                let _ = tokio::fs::remove_file(&stage).await;
                return Err(ConnectError::QuotaExceeded(
                    "file exceeded offered size".into(),
                ));
            }
            file.write_all(&buf[..n]).await?;
        }
        file.flush().await?;
    }

    let done = match read_frame::<_, Message>(&mut ctrl_recv, MAX_FRAME).await? {
        Message::TransferDone(d) => d,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected TransferDone, got {other:?}"
            )));
        }
    };

    if done.blake3_hashes.len() != offer.items.len() {
        let _ = write_frame(
            &mut ctrl_send,
            &Message::TransferOutcome(TransferOutcome {
                transfer_id: offer.transfer_id.clone(),
                ok: false,
                error: Some("hash count mismatch".into()),
            }),
            MAX_CONTROL_FRAME,
        )
        .await;
        return Err(ConnectError::Protocol("hash count mismatch".into()));
    }

    for (idx, item) in offer.items.iter().enumerate() {
        let rel = validate_relative_path(&item.path)?;
        if item.dir {
            tokio::fs::create_dir_all(dest_root.join(&rel)).await?;
            continue;
        }
        let stage = staging_path_for(dest_root, &offer.transfer_id, &rel);
        let final_dest = unique_destination_path(dest_root, &rel);
        if let Err(e) = finalize_verified_file(&stage, &final_dest, &done.blake3_hashes[idx]) {
            let _ = write_frame(
                &mut ctrl_send,
                &Message::TransferOutcome(TransferOutcome {
                    transfer_id: offer.transfer_id.clone(),
                    ok: false,
                    error: Some(e.to_string()),
                }),
                MAX_CONTROL_FRAME,
            )
            .await;
            let _ = ctrl_send.finish();
            return Err(e);
        }
    }

    cleanup_staging_dir(dest_root, &offer.transfer_id);

    write_frame(
        &mut ctrl_send,
        &Message::TransferOutcome(TransferOutcome {
            transfer_id: offer.transfer_id.clone(),
            ok: true,
            error: None,
        }),
        MAX_CONTROL_FRAME,
    )
    .await?;
    let _ = ctrl_send.finish();

    Ok((offer.transfer_id, total_bytes, offer.items.len()))
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
