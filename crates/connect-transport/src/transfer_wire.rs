//! Streaming EasyDrop file transfer over QUIC unidirectional streams with pipelined
//! disk I/O, overlapped BLAKE3 verification, bounded parallel streams, resume, and staging cleanup.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use connect_core::{ConnectError, Fingerprint, Result};
use connect_protocol::{
    FileHeader, MAX_CONTROL_FRAME, MAX_FRAME, Message, TransferAccept, TransferDone, TransferItem,
    TransferOffer, TransferOutcome, TransferReject, read_frame, write_frame,
};
use connect_transfer::{
    CHUNK_SIZE, MAX_MANIFEST_ITEMS, MAX_TRANSFER_BYTES, available_disk_bytes, blake3_file,
    cleanup_staging_dir, finalize_verified_file, staging_path_for, unique_destination_path,
    validate_manifest, validate_relative_path,
};
use tokio::sync::mpsc;

/// Bounded number of files streamed simultaneously in a multi-file batch (e.g. photo bursts).
pub const MAX_PARALLEL_STREAMS: usize = 4;

/// Bounded queue depth between blocking disk I/O and async QUIC streams.
const PIPE_DEPTH: usize = 4;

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

/// Privacy-safe stage timing metrics for an incoming EasyDrop transfer (no names or paths).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReceiveTimings {
    pub bytes_received: u64,
    pub item_count: usize,
    pub first_read_ms: Option<u128>,
    pub last_write_ms: u128,
    pub verify_ms: u128,
    pub publish_ms: u128,
    pub total_ms: u128,
}

/// Source handle for a regular file: either a local filesystem path or an already-open `File`
/// (used for zero-copy Android SAF `ContentResolver` file descriptors).
pub enum TransferSource {
    Path(PathBuf),
    OpenFile(File),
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

/// Send validated source items with pipelined disk I/O, single-pass BLAKE3 hashing, and timings.
pub async fn send_transfer_timed(
    conn: &quinn::Connection,
    transfer_id: &str,
    items: &[TransferItem],
    sources: &[Option<PathBuf>],
) -> Result<TransferTimings> {
    let wrapped: Vec<Option<TransferSource>> = sources
        .iter()
        .map(|o| o.clone().map(TransferSource::Path))
        .collect();
    send_sources_timed(conn, transfer_id, items, wrapped).await
}

/// Send validated items directly from open [`TransferSource`] handles (zero-copy for Android SAF FDs).
pub async fn send_sources_timed(
    conn: &quinn::Connection,
    transfer_id: &str,
    items: &[TransferItem],
    sources: Vec<Option<TransferSource>>,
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

    let mut hashes = vec![String::new(); items.len()];
    let mut bytes_sent = 0u64;
    let mut resumed_bytes = 0u64;
    let mut first_byte_ms: Option<u128> = None;

    let mut pending: Vec<(usize, u64, u64, TransferSource)> = Vec::new();
    for (idx, (item, src_opt)) in items.iter().zip(sources).enumerate() {
        if item.dir {
            continue;
        }
        let src = src_opt
            .ok_or_else(|| ConnectError::Protocol("missing source handle for file item".into()))?;
        let offset = accept
            .resume_offsets
            .get(idx)
            .copied()
            .unwrap_or(0)
            .min(item.size);
        resumed_bytes = resumed_bytes.saturating_add(offset);
        pending.push((idx, item.size, offset, src));
    }

    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_PARALLEL_STREAMS));
    let mut join_set = tokio::task::JoinSet::new();

    for (idx, size, offset, src) in pending {
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ConnectError::Cancelled)?;
        let conn_c = conn.clone();
        let tx_id = transfer_id.to_string();
        join_set.spawn(async move {
            let _permit = permit;
            let res = stream_one_file(&conn_c, &tx_id, idx as u32, size, offset, src, start).await;
            (idx, res)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        let (idx, res) =
            joined.map_err(|e| ConnectError::Transport(format!("send worker panic: {e}")))?;
        let (hash, sent, item_first_ms) = res?;
        hashes[idx] = hash;
        bytes_sent = bytes_sent.saturating_add(sent);
        if let Some(ms) = item_first_ms {
            first_byte_ms = Some(first_byte_ms.map_or(ms, |prev| prev.min(ms)));
        }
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

/// Pipelined single-file sender: a blocking thread reads & hashes chunks into a bounded
/// channel while the async task writes the previous chunk onto the QUIC stream concurrently.
async fn stream_one_file(
    conn: &quinn::Connection,
    transfer_id: &str,
    item_index: u32,
    expected_size: u64,
    offset: u64,
    src: TransferSource,
    start: Instant,
) -> Result<(String, u64, Option<u128>)> {
    let mut stream = conn
        .open_uni()
        .await
        .map_err(|e| ConnectError::Transport(format!("open file stream: {e}")))?;
    let hdr = FileHeader {
        transfer_id: transfer_id.to_string(),
        item_index,
        offset,
    };
    write_frame(&mut stream, &hdr, MAX_CONTROL_FRAME).await?;

    let chunk_cap = expected_size.max(1).min(CHUNK_SIZE as u64) as usize;
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(PIPE_DEPTH);
    let reader_handle = tokio::task::spawn_blocking(move || -> Result<String> {
        let mut file = match src {
            TransferSource::Path(p) => File::open(p)?,
            TransferSource::OpenFile(mut f) => {
                let _ = f.seek(SeekFrom::Start(0));
                f
            }
        };
        let mut hasher = blake3::Hasher::new();

        if offset > 0 {
            let mut prefix_buf = vec![0u8; chunk_cap];
            let mut remaining = offset;
            while remaining > 0 {
                let to_read = (remaining as usize).min(prefix_buf.len());
                let n = file.read(&mut prefix_buf[..to_read])?;
                if n == 0 {
                    return Err(ConnectError::Protocol(
                        "source file truncated during resume".into(),
                    ));
                }
                hasher.update(&prefix_buf[..n]);
                remaining -= n as u64;
            }
        }

        loop {
            let mut chunk = vec![0u8; chunk_cap];
            let n = file.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            chunk.truncate(n);
            hasher.update(&chunk);
            if tx.blocking_send(chunk).is_err() {
                break;
            }
        }
        Ok(hasher.finalize().to_hex().to_string())
    });

    let mut sent = 0u64;
    let mut first_byte_ms: Option<u128> = None;
    while let Some(chunk) = rx.recv().await {
        stream
            .write_all(&chunk)
            .await
            .map_err(|e| ConnectError::Transport(format!("stream write: {e}")))?;
        if first_byte_ms.is_none() {
            first_byte_ms = Some(start.elapsed().as_millis());
        }
        sent = sent.saturating_add(chunk.len() as u64);
    }
    stream
        .finish()
        .map_err(|e| ConnectError::Transport(format!("stream finish: {e}")))?;

    let hash = reader_handle
        .await
        .map_err(|e| ConnectError::Transport(format!("reader task join: {e}")))??;
    Ok((hash, sent, first_byte_ms))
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
    let (id, bytes, count, _timings) = receive_transfer_timed(conn, dest_root, approve).await?;
    Ok((id, bytes, count))
}

/// Same as [`receive_transfer`], additionally returning privacy-safe stage timings.
pub async fn receive_transfer_timed<F>(
    conn: &quinn::Connection,
    dest_root: &Path,
    approve: F,
) -> Result<(String, u64, usize, ReceiveTimings)>
where
    F: FnOnce(&TransferOffer) -> bool,
{
    let start = Instant::now();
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

    receive_transfer_offer_timed(conn, ctrl_send, ctrl_recv, offer, dest_root, approve, start).await
}

/// Process an already-read [`TransferOffer`] on an accepted bidirectional control stream.
pub async fn receive_transfer_offer<F>(
    conn: &quinn::Connection,
    ctrl_send: quinn::SendStream,
    ctrl_recv: quinn::RecvStream,
    offer: TransferOffer,
    dest_root: &Path,
    approve: F,
) -> Result<(String, u64, usize)>
where
    F: FnOnce(&TransferOffer) -> bool,
{
    let (id, bytes, count, _timings) = receive_transfer_offer_timed(
        conn,
        ctrl_send,
        ctrl_recv,
        offer,
        dest_root,
        approve,
        Instant::now(),
    )
    .await?;
    Ok((id, bytes, count))
}

#[allow(clippy::too_many_arguments)]
async fn receive_transfer_offer_timed<F>(
    conn: &quinn::Connection,
    mut ctrl_send: quinn::SendStream,
    mut ctrl_recv: quinn::RecvStream,
    offer: TransferOffer,
    dest_root: &Path,
    approve: F,
    start: Instant,
) -> Result<(String, u64, usize, ReceiveTimings)>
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
            resume_offsets: resume_offsets.clone(),
        }),
        MAX_CONTROL_FRAME,
    )
    .await?;

    // Track seen item indices (reject duplicates) and collect verified hashes as files close.
    let mut seen_indices = HashSet::with_capacity(expected_files);
    let mut computed_hashes: Vec<Option<String>> = vec![None; offer.items.len()];
    let mut first_read_ms: Option<u128> = None;

    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_PARALLEL_STREAMS));
    let mut join_set = tokio::task::JoinSet::new();

    for _ in 0..expected_files {
        let mut recv = conn
            .accept_uni()
            .await
            .map_err(|e| ConnectError::Transport(format!("accept file stream: {e}")))?;
        let hdr: FileHeader = read_frame(&mut recv, MAX_CONTROL_FRAME).await?;
        if hdr.transfer_id != offer.transfer_id {
            return Err(ConnectError::Protocol("mismatched transfer_id".into()));
        }
        let idx = hdr.item_index as usize;
        if !seen_indices.insert(idx) {
            return Err(ConnectError::Protocol(format!(
                "duplicate stream for item index {idx}"
            )));
        }
        let item = offer
            .items
            .get(idx)
            .ok_or_else(|| ConnectError::Protocol("invalid item index".into()))?;
        if item.dir {
            return Err(ConnectError::Protocol(
                "file stream targets directory".into(),
            ));
        }
        if hdr.offset != resume_offsets[idx] {
            return Err(ConnectError::Protocol(format!(
                "inconsistent resume offset for item {idx}: got {}, expected {}",
                hdr.offset, resume_offsets[idx]
            )));
        }

        let rel = validate_relative_path(&item.path)?;
        let stage = staging_path_for(dest_root, &offer.transfer_id, &rel);
        let expected_size = item.size;
        let offset = hdr.offset;
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ConnectError::Cancelled)?;

        join_set.spawn(async move {
            let _permit = permit;
            let res = receive_one_file(recv, stage, offset, expected_size, start).await;
            (idx, res)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        let (idx, res) =
            joined.map_err(|e| ConnectError::Transport(format!("receive worker panic: {e}")))?;
        let (hash, item_first_ms) = res?;
        computed_hashes[idx] = Some(hash);
        if let Some(ms) = item_first_ms {
            first_read_ms = Some(first_read_ms.map_or(ms, |prev| prev.min(ms)));
        }
    }
    let last_write_ms = start.elapsed().as_millis();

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

    // Verify digests against the overlapped hashes computed during receive (no extra disk pass!).
    let verify_start = Instant::now();
    for (idx, item) in offer.items.iter().enumerate() {
        if item.dir {
            continue;
        }
        let rel = validate_relative_path(&item.path)?;
        let stage = staging_path_for(dest_root, &offer.transfer_id, &rel);
        let expected = &done.blake3_hashes[idx];
        let actual_ok = computed_hashes[idx]
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(expected));
        if !actual_ok {
            let _ = std::fs::remove_file(&stage);
            let err = ConnectError::IntegrityMismatch {
                path: dest_root.join(&rel).display().to_string(),
            };
            let _ = write_frame(
                &mut ctrl_send,
                &Message::TransferOutcome(TransferOutcome {
                    transfer_id: offer.transfer_id.clone(),
                    ok: false,
                    error: Some(err.to_string()),
                }),
                MAX_CONTROL_FRAME,
            )
            .await;
            let _ = ctrl_send.finish();
            return Err(err);
        }
    }
    let verify_ms = verify_start.elapsed().as_millis();

    // Publish all verified staged files atomically and remove the empty staging directory.
    let publish_start = Instant::now();
    for item in &offer.items {
        let rel = validate_relative_path(&item.path)?;
        if item.dir {
            tokio::fs::create_dir_all(dest_root.join(&rel)).await?;
            continue;
        }
        let stage = staging_path_for(dest_root, &offer.transfer_id, &rel);
        let final_dest = unique_destination_path(dest_root, &rel);
        if let Some(parent) = final_dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::rename(&stage, &final_dest).is_err() {
            // Cross-filesystem fallback still checks integrity via finalize_verified_file.
            let expected = &done.blake3_hashes[offer
                .items
                .iter()
                .position(|i| i.path == item.path)
                .unwrap_or(0)];
            finalize_verified_file(&stage, &final_dest, expected)?;
        }
    }
    cleanup_staging_dir(dest_root, &offer.transfer_id);
    let publish_ms = publish_start.elapsed().as_millis();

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

    let timings = ReceiveTimings {
        bytes_received: total_bytes,
        item_count: offer.items.len(),
        first_read_ms,
        last_write_ms,
        verify_ms,
        publish_ms,
        total_ms: start.elapsed().as_millis(),
    };
    tracing::info!(
        target: "easydrop_rx_perf",
        bytes_received = timings.bytes_received,
        item_count = timings.item_count,
        first_read_ms = ?timings.first_read_ms,
        last_write_ms = timings.last_write_ms,
        verify_ms = timings.verify_ms,
        publish_ms = timings.publish_ms,
        total_ms = timings.total_ms,
        "receive complete"
    );

    Ok((offer.transfer_id, total_bytes, offer.items.len(), timings))
}

/// Pipelined single-file receiver with inline BLAKE3 hashing on fresh files (`offset == 0`)
/// and full staged-file readback verification on resumed files (`offset > 0`).
async fn receive_one_file(
    mut recv: quinn::RecvStream,
    stage: PathBuf,
    offset: u64,
    expected_size: u64,
    start: Instant,
) -> Result<(String, Option<u128>)> {
    let chunk_cap = expected_size.max(1).min(CHUNK_SIZE as u64) as usize;
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(PIPE_DEPTH);
    let stage_c = stage.clone();
    let writer_handle = tokio::task::spawn_blocking(move || -> Result<String> {
        if let Some(parent) = stage_c.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&stage_c)?;
        if offset > 0 {
            file.seek(SeekFrom::Start(offset))?;
        } else {
            file.set_len(0)?;
        }
        let mut hasher = (offset == 0).then(blake3::Hasher::new);
        while let Some(chunk) = rx.blocking_recv() {
            if let Some(h) = hasher.as_mut() {
                h.update(&chunk);
            }
            file.write_all(&chunk)?;
        }
        file.flush()?;
        drop(file);

        // Fresh files were hashed inline during write; resumed files verify full staged content.
        match hasher {
            Some(h) => Ok(h.finalize().to_hex().to_string()),
            None => blake3_file(&stage_c),
        }
    });

    let mut received = offset;
    let mut first_read_ms: Option<u128> = None;
    loop {
        let mut buf = vec![0u8; chunk_cap];
        let mut filled = 0usize;
        while filled < buf.len() {
            match recv
                .read(&mut buf[filled..])
                .await
                .map_err(|e| ConnectError::Transport(format!("stream read: {e}")))?
            {
                Some(0) | None => break,
                Some(n) => {
                    if first_read_ms.is_none() {
                        first_read_ms = Some(start.elapsed().as_millis());
                    }
                    filled += n;
                }
            }
        }
        if filled == 0 {
            break;
        }
        buf.truncate(filled);
        received = received.saturating_add(filled as u64);
        if received > expected_size {
            drop(tx);
            let _ = writer_handle.await;
            let _ = std::fs::remove_file(&stage);
            return Err(ConnectError::QuotaExceeded(
                "file exceeded offered size".into(),
            ));
        }
        if tx.send(buf).await.is_err() {
            break;
        }
    }
    drop(tx);

    let hash = writer_handle
        .await
        .map_err(|e| ConnectError::Transport(format!("writer task join: {e}")))??;

    if received != expected_size {
        let _ = std::fs::remove_file(&stage);
        return Err(ConnectError::Protocol(format!(
            "short file transfer: received {received} bytes, expected {expected_size}"
        )));
    }
    Ok((hash, first_read_ms))
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
