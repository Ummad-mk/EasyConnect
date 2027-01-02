//! Streaming EasyDrop file transfer over QUIC unidirectional streams with recycled buffer
//! pools, overlapped BLAKE3 verification, bounded parallel streams, resume, and staging cleanup.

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

/// Number of recycled buffers per stream pipeline (4 × 512 KiB = 2 MiB ceiling per stream).
const PIPE_DEPTH: usize = 4;

/// Privacy-safe stage timing metrics for an outgoing EasyDrop transfer (no names or paths).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransferTimings {
    pub bytes_sent: u64,
    pub resumed_bytes: u64,
    pub offer_ms: u128,
    pub first_byte_ms: Option<u128>,
    pub last_byte_ms: u128,
    /// Cumulative time waiting for an empty source channel across all streams.
    pub source_wait_ms: u128,
    pub total_ms: u128,
}

impl TransferTimings {
    pub fn average_bps(&self) -> Option<u64> {
        rate(self.bytes_sent, self.total_ms.saturating_sub(self.offer_ms))
    }
}

fn rate(bytes: u64, ms: u128) -> Option<u64> {
    (bytes > 0 && ms > 0).then(|| ((bytes as u128 * 1000) / ms) as u64)
}

#[derive(Default)]
pub struct ReceiveProgress {
    started: std::sync::OnceLock<Instant>,
    bytes: std::sync::atomic::AtomicU64,
}

impl ReceiveProgress {
    pub fn snapshot(&self) -> (u64, Option<u64>) {
        let bytes = self.bytes.load(std::sync::atomic::Ordering::Relaxed);
        (
            bytes,
            self.started
                .get()
                .and_then(|start| rate(bytes, start.elapsed().as_millis())),
        )
    }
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
    send_sources_timed_with_concurrency(conn, transfer_id, items, sources, MAX_PARALLEL_STREAMS)
        .await
}

/// Same as [`send_sources_timed`], with an explicit bounded stream concurrency cap.
pub async fn send_sources_timed_with_concurrency(
    conn: &quinn::Connection,
    transfer_id: &str,
    items: &[TransferItem],
    sources: Vec<Option<TransferSource>>,
    max_concurrency: usize,
) -> Result<TransferTimings> {
    send_with_progress(conn, transfer_id, items, sources, max_concurrency, None).await
}

pub async fn send_with_progress(
    conn: &quinn::Connection,
    transfer_id: &str,
    items: &[TransferItem],
    sources: Vec<Option<TransferSource>>,
    max_concurrency: usize,
    progress: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
) -> Result<TransferTimings> {
    let start = Instant::now();
    // Avoid competing sequential readers and disk writers on large video batches.
    let large = items
        .iter()
        .filter(|i| !i.dir && i.size >= 32 << 20)
        .count();
    let max_conc = max_concurrency.clamp(1, if large > 1 { 2 } else { 16 });
    if sources.len() != items.len() {
        return Err(ConnectError::Protocol(
            "source count changed before sending".into(),
        ));
    }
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

    let accept = match read_frame::<_, Message>(&mut ctrl_recv, MAX_CONTROL_FRAME)
        .await
        .map_err(|e| {
            ConnectError::Transport(format!(
                "No response to file offer. Check receiving on the other device. {e}"
            ))
        })? {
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
    // One controller for the connection, even when multiple files share it.
    // Dropping the task set stops sampling on completion, cancellation or error.
    #[cfg(target_os = "android")]
    let mut control = tokio::task::JoinSet::new();
    #[cfg(target_os = "android")]
    if total_bytes >= 16 << 20 {
        let link = conn.clone();
        link.set_send_window(2 << 20);
        control.spawn(async move {
            let mut queue = UploadWindow::default();
            let mut previous = link.stats().udp_tx.bytes;
            let mut sampled = std::time::Instant::now();
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                let stats = link.stats();
                let elapsed = sampled.elapsed();
                let sent = stats.udp_tx.bytes.saturating_sub(previous);
                previous = stats.udp_tx.bytes;
                sampled = std::time::Instant::now();
                let rate = (sent as f64 / elapsed.as_secs_f64()) as u64;
                if let Some(limit) = queue.sample(stats.path.rtt, stats.path.min_rtt, rate) {
                    link.set_send_window(limit);
                }
            }
        });
    }

    let mut hashes = vec![String::new(); items.len()];
    let mut bytes_sent = 0u64;
    let mut source_wait_ms = 0u128;
    let mut resumed_bytes = 0u64;
    let mut first_byte_ms: Option<u128> = None;

    let mut join_set = tokio::task::JoinSet::new();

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

        // Drain completed tasks before exceeding `max_conc` so memory stays bounded on large batches.
        while join_set.len() >= max_conc {
            let Some(joined) = join_set.join_next().await else {
                break;
            };
            let (done_idx, res) =
                joined.map_err(|e| ConnectError::Transport(format!("send worker panic: {e}")))?;
            let (hash, sent, item_first_ms, wait) = res?;
            source_wait_ms += wait;
            hashes[done_idx] = hash;
            bytes_sent = bytes_sent.saturating_add(sent);
            if let Some(ms) = item_first_ms {
                first_byte_ms = Some(first_byte_ms.map_or(ms, |prev| prev.min(ms)));
            }
        }

        let conn_c = conn.clone();
        let tx_id = transfer_id.to_string();
        let size = item.size;
        let progress = progress.clone();
        join_set.spawn(async move {
            let res = stream_one_file(
                &conn_c, &tx_id, idx as u32, size, offset, src, start, progress,
            )
            .await;
            (idx, res)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        let (done_idx, res) =
            joined.map_err(|e| ConnectError::Transport(format!("send worker panic: {e}")))?;
        let (hash, sent, item_first_ms, wait) = res?;
        source_wait_ms += wait;
        hashes[done_idx] = hash;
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

    match read_frame::<_, Message>(&mut ctrl_recv, MAX_CONTROL_FRAME)
        .await
        .map_err(|e| {
            ConnectError::Transport(format!(
                "Delivery unconfirmed. Check the receiving device before retrying. {e}"
            ))
        })? {
        Message::TransferOutcome(out) if out.ok => {
            let timings = TransferTimings {
                bytes_sent,
                resumed_bytes,
                offer_ms,
                first_byte_ms,
                last_byte_ms,
                source_wait_ms,
                total_ms: start.elapsed().as_millis(),
            };
            let stats = conn.stats();
            tracing::info!(
                target: "easydrop_perf",
                sent_packets = stats.path.sent_packets,
                lost_packets = stats.path.lost_packets,
                ack_frames = stats.frame_rx.acks,
                mtu = stats.path.current_mtu,
                rtt_us = stats.path.rtt.as_micros() as u64,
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

// Quinn may retain slices for retransmission. Recycle only after the final slice
// is released, and never block the transport thread waiting for the reader.
struct SendBlock {
    data: Vec<u8>,
    recycle: mpsc::Sender<Vec<u8>>,
}

impl AsRef<[u8]> for SendBlock {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

impl Drop for SendBlock {
    fn drop(&mut self) {
        let _ = self.recycle.try_send(std::mem::take(&mut self.data));
    }
}

/// Hand owned buffers to Quinn without a second payload copy.
#[allow(clippy::too_many_arguments)]
async fn stream_one_file(
    conn: &quinn::Connection,
    transfer_id: &str,
    item_index: u32,
    expected_size: u64,
    offset: u64,
    src: TransferSource,
    start: Instant,
    progress: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
) -> Result<(String, u64, Option<u128>, u128)> {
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
    let pool_slots = if expected_size <= CHUNK_SIZE as u64 {
        1
    } else {
        PIPE_DEPTH
    };
    let (data_tx, mut data_rx) = mpsc::channel::<Vec<u8>>(pool_slots);
    let (free_tx, mut free_rx) = mpsc::channel::<Vec<u8>>(pool_slots);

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

        // The bounded data channel and QUIC send window cap read-ahead. Waiting
        // for a particular buffer here could stall the stream on a delayed ACK.
        let mut remaining = expected_size - offset;
        while remaining > 0 && !data_tx.is_closed() {
            let mut chunk = free_rx.try_recv().unwrap_or_default();
            let n = remaining.min(chunk_cap as u64) as usize;
            chunk.resize(n, 0);
            file.read_exact(&mut chunk).map_err(|e| match e.kind() {
                std::io::ErrorKind::UnexpectedEof => ConnectError::Protocol(
                    "File was truncated during transfer. Select it again.".into(),
                ),
                _ => e.into(),
            })?;
            remaining -= n as u64;
            hasher.update(&chunk);
            if data_tx.blocking_send(chunk).is_err() {
                break;
            }
        }
        if remaining == 0 && file.read(&mut [0u8; 1])? != 0 {
            return Err(ConnectError::Protocol(
                "File grew during transfer. Select it again.".into(),
            ));
        }
        Ok(hasher.finalize().to_hex().to_string())
    });

    let mut sent = 0u64;
    let mut first_byte_ms: Option<u128> = None;
    let mut source_wait = std::time::Duration::ZERO;
    loop {
        let chunk = match data_rx.try_recv() {
            Ok(chunk) => chunk,
            Err(mpsc::error::TryRecvError::Disconnected) => break,
            Err(mpsc::error::TryRecvError::Empty) => {
                let waiting = Instant::now();
                let Some(chunk) = data_rx.recv().await else {
                    break;
                };
                source_wait += waiting.elapsed();
                chunk
            }
        };
        let n = chunk.len() as u64;
        stream
            .write_chunk(bytes::Bytes::from_owner(SendBlock {
                data: chunk,
                recycle: free_tx.clone(),
            }))
            .await
            .map_err(|e| ConnectError::Transport(format!("stream write: {e}")))?;
        if first_byte_ms.is_none() {
            first_byte_ms = Some(start.elapsed().as_millis());
        }
        sent = sent.saturating_add(n);
        if let Some(bytes) = &progress {
            bytes.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        }
    }
    drop(free_tx);
    if sent + offset != expected_size {
        reader_handle
            .await
            .map_err(|e| ConnectError::Transport(format!("reader task join: {e}")))??;
        return Err(ConnectError::Protocol(
            "File size changed during transfer. Select the file again.".into(),
        ));
    }
    stream
        .finish()
        .map_err(|e| ConnectError::Transport(format!("stream finish: {e}")))?;

    let hash = reader_handle
        .await
        .map_err(|e| ConnectError::Transport(format!("reader task join: {e}")))??;
    Ok((hash, sent, first_byte_ms, source_wait.as_millis()))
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

    receive_transfer_offer_timed(
        conn,
        ctrl_send,
        ctrl_recv,
        offer,
        dest_root,
        approve,
        start,
        Default::default(),
    )
    .await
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
        Default::default(),
    )
    .await?;
    Ok((id, bytes, count))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn receive_transfer_offer_timed<F>(
    conn: &quinn::Connection,
    mut ctrl_send: quinn::SendStream,
    mut ctrl_recv: quinn::RecvStream,
    offer: TransferOffer,
    dest_root: &Path,
    approve: F,
    start: Instant,
    progress: std::sync::Arc<ReceiveProgress>,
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

    if std::fs::create_dir_all(dest_root).is_err() {
        let reason = "Receiving folder unavailable. Choose a writable folder on the receiver.";
        write_frame(
            &mut ctrl_send,
            &Message::TransferReject(TransferReject {
                transfer_id: offer.transfer_id.clone(),
                reason: reason.into(),
            }),
            MAX_CONTROL_FRAME,
        )
        .await?;
        let _ = ctrl_send.finish();
        return Err(ConnectError::Transport(reason.into()));
    }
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

    // Validate & normalize paths once; cache staging paths and resume offsets.
    let mut normalized_paths = Vec::with_capacity(offer.items.len());
    let mut staging_paths = Vec::with_capacity(offer.items.len());
    let mut resume_offsets = Vec::with_capacity(offer.items.len());
    let mut expected_files = 0usize;
    let mut created_stage_dirs: HashSet<PathBuf> = HashSet::new();

    for item in &offer.items {
        let rel = validate_relative_path(&item.path)?;
        let stage = staging_path_for(dest_root, &offer.transfer_id, &rel);
        if item.dir {
            resume_offsets.push(0);
        } else {
            expected_files += 1;
            let existing = std::fs::metadata(&stage)
                .map(|m| m.len().min(item.size))
                .unwrap_or(0);
            if let Some(parent) = stage.parent()
                && created_stage_dirs.insert(parent.to_path_buf())
            {
                std::fs::create_dir_all(parent)?;
            }
            resume_offsets.push(existing);
        }
        normalized_paths.push(rel);
        staging_paths.push(stage);
    }

    let _ = progress.started.set(Instant::now());
    write_frame(
        &mut ctrl_send,
        &Message::TransferAccept(TransferAccept {
            transfer_id: offer.transfer_id.clone(),
            resume_offsets: resume_offsets.clone(),
        }),
        MAX_CONTROL_FRAME,
    )
    .await?;

    let mut seen_indices = HashSet::with_capacity(expected_files);
    let mut computed_hashes: Vec<Option<String>> = vec![None; offer.items.len()];
    let mut first_read_ms: Option<u128> = None;
    let mut join_set = tokio::task::JoinSet::new();

    for _ in 0..expected_files {
        // Keep active receive workers bounded so 1,000+ file batches stay flat in memory.
        while join_set.len() >= MAX_PARALLEL_STREAMS {
            let Some(joined) = join_set.join_next().await else {
                break;
            };
            let (done_idx, res) = joined
                .map_err(|e| ConnectError::Transport(format!("receive worker panic: {e}")))?;
            let (hash, item_first_ms) = res?;
            computed_hashes[done_idx] = Some(hash);
            if let Some(ms) = item_first_ms {
                first_read_ms = Some(first_read_ms.map_or(ms, |prev| prev.min(ms)));
            }
        }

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

        let stage = staging_paths[idx].clone();
        let expected_size = item.size;
        let offset = hdr.offset;
        let meter = progress.clone();
        join_set.spawn(async move {
            let res = receive_one_file(recv, stage, offset, expected_size, start, meter).await;
            (idx, res)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        let (done_idx, res) =
            joined.map_err(|e| ConnectError::Transport(format!("receive worker panic: {e}")))?;
        let (hash, item_first_ms) = res?;
        computed_hashes[done_idx] = Some(hash);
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

    let verify_start = Instant::now();
    for (idx, item) in offer.items.iter().enumerate() {
        if item.dir {
            continue;
        }
        let expected = &done.blake3_hashes[idx];
        let actual_ok = computed_hashes[idx]
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(expected));
        if !actual_ok {
            let _ = std::fs::remove_file(&staging_paths[idx]);
            let err = ConnectError::IntegrityMismatch {
                path: dest_root.join(&normalized_paths[idx]).display().to_string(),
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

    // Publish all verified staged files, caching created destination directories.
    let publish_start = Instant::now();
    let mut created_dest_dirs: HashSet<PathBuf> = HashSet::new();
    for (idx, item) in offer.items.iter().enumerate() {
        let rel = &normalized_paths[idx];
        if item.dir {
            let dir_path = dest_root.join(rel);
            if created_dest_dirs.insert(dir_path.clone()) {
                std::fs::create_dir_all(&dir_path)?;
            }
            continue;
        }
        let stage = &staging_paths[idx];
        let final_dest = unique_destination_path(dest_root, rel);
        if let Some(parent) = final_dest.parent()
            && created_dest_dirs.insert(parent.to_path_buf())
        {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::rename(stage, &final_dest).is_err() {
            finalize_verified_file(stage, &final_dest, &done.blake3_hashes[idx])?;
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

/// Pipelined single-file receiver with recycled buffer pool and inline BLAKE3 hashing.
async fn receive_one_file(
    mut recv: quinn::RecvStream,
    stage: PathBuf,
    offset: u64,
    expected_size: u64,
    start: Instant,
    meter: std::sync::Arc<ReceiveProgress>,
) -> Result<(String, Option<u128>)> {
    let chunk_cap = expected_size.max(1).min(CHUNK_SIZE as u64) as usize;
    let pool_slots = if expected_size <= CHUNK_SIZE as u64 {
        1
    } else {
        PIPE_DEPTH
    };
    let (data_tx, mut data_rx) = mpsc::channel::<Vec<u8>>(pool_slots);
    let (free_tx, mut free_rx) = mpsc::channel::<Vec<u8>>(pool_slots);
    for _ in 0..pool_slots {
        let _ = free_tx.try_send(vec![0u8; chunk_cap]);
    }

    let stage_c = stage.clone();
    let writer_handle = tokio::task::spawn_blocking(move || -> Result<String> {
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
        while let Some(chunk) = data_rx.blocking_recv() {
            if let Some(h) = hasher.as_mut() {
                h.update(&chunk);
            }
            file.write_all(&chunk)?;
            let _ = free_tx.try_send(chunk);
        }
        file.flush()?;
        drop(file);

        match hasher {
            Some(h) => Ok(h.finalize().to_hex().to_string()),
            None => blake3_file(&stage_c),
        }
    });

    let mut received = offset;
    let mut first_read_ms: Option<u128> = None;
    while let Some(mut buf) = free_rx.recv().await {
        buf.resize(chunk_cap, 0);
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
            drop(data_tx);
            let _ = writer_handle.await;
            let _ = std::fs::remove_file(&stage);
            return Err(ConnectError::QuotaExceeded(
                "file exceeded offered size".into(),
            ));
        }
        meter
            .bytes
            .fetch_add(filled as u64, std::sync::atomic::Ordering::Relaxed);
        if data_tx.send(buf).await.is_err() {
            break;
        }
    }
    drop(data_tx);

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

#[cfg(test)]
mod rate_tests {
    use super::*;
    #[test]
    fn rate_excludes_approval_and_unmeasured_samples() {
        let mut t = TransferTimings {
            bytes_sent: 150_000_000,
            total_ms: 12000,
            offer_ms: 10000,
            ..Default::default()
        };
        assert_eq!(t.average_bps(), Some(75_000_000));
        t.offer_ms = t.total_ms;
        assert_eq!(t.average_bps(), None);
        assert_eq!(rate(0, 10), None);
    }
}

// Bound application read-ahead independently of BBR's congestion and pacing decisions.
// Only respond to sustained queueing above the measured path minimum. A high base
// RTT on a slower route is not itself evidence of local buffer buildup.
#[cfg(any(target_os = "android", test))]
struct UploadWindow {
    limit: u64,
    streak: i8,
    recent_rate: u64,
}

#[cfg(any(target_os = "android", test))]
impl Default for UploadWindow {
    fn default() -> Self {
        Self {
            limit: 2 << 20,
            streak: 0,
            recent_rate: 0,
        }
    }
}

#[cfg(any(target_os = "android", test))]
impl UploadWindow {
    fn sample(
        &mut self,
        rtt: std::time::Duration,
        minimum: std::time::Duration,
        bytes_per_second: u64,
    ) -> Option<u64> {
        let delay = rtt.saturating_sub(minimum).as_millis();
        // A transient scheduling gap must not collapse the window. Track new
        // peaks immediately, then decay over several 120 ms samples.
        self.recent_rate = bytes_per_second.max(self.recent_rate - self.recent_rate / 4);
        // Budget one base RTT and at most 20 ms of queued data. Using the full
        // inflated RTT here let a backlog keep its own queue permanently full.
        let budget = rtt.min(minimum.saturating_add(std::time::Duration::from_millis(20)));
        let in_flight = (self.recent_rate as f64 * budget.as_secs_f64()) as u64;
        let floor = in_flight.saturating_add(256 << 10).clamp(1 << 20, 2 << 20);
        self.streak = if delay >= 18 {
            self.streak.max(0) + 1
        } else if delay <= 12 {
            self.streak.min(0) - 1
        } else {
            0
        };
        let prev = self.limit;
        if self.streak >= 2 {
            self.limit = (prev * 3 / 4).max(floor);
        } else if self.streak <= -3 {
            self.limit = (prev + (256 << 10)).min(2 << 20);
        } else {
            return None;
        }
        self.streak = 0;
        (prev != self.limit).then_some(self.limit)
    }
}

#[test]
fn upload_window_ignores_spikes_and_recovers() {
    use std::time::Duration as D;
    let mut window = UploadWindow::default();
    let low = D::from_millis(4);
    let high = D::from_millis(35);
    assert_eq!(window.sample(high, low, 20_000_000), None);
    assert_eq!(window.sample(low, low, 20_000_000), None);
    for _ in 0..10 {
        window.sample(high, low, 20_000_000);
    }
    assert_eq!(window.limit, 1 << 20);
    // Four 256 KiB increases, each after three low-delay samples.
    for _ in 0..(4 * 3) {
        window.sample(low, low, 20_000_000);
    }
    assert_eq!(window.limit, 2 << 20);
    for _ in 0..10 {
        window.sample(high, high, 20_000_000);
    }
    assert_eq!(window.limit, 2 << 20);
}

#[test]
fn upload_window_preserves_busy_links_and_reopens_after_a_slow_period() {
    use std::time::Duration as D;
    let mut window = UploadWindow::default();
    let low = D::from_millis(3);
    let high = D::from_millis(26);
    for _ in 0..6 {
        assert_eq!(window.sample(high, low, 82_000_000), None);
    }
    for _ in 0..6 {
        window.sample(high, low, 22_000_000);
    }
    assert_eq!(window.limit, 1 << 20);
    assert_eq!(window.sample(high, low, 82_000_000), None);
    assert_eq!(window.sample(high, low, 82_000_000), Some(2 << 20));
}

#[test]
fn upload_window_does_not_treat_backlog_as_path_capacity() {
    use std::time::Duration as D;
    let minimum = D::from_millis(3);
    let mut window = UploadWindow::default();
    for _ in 0..6 {
        window.sample(D::from_millis(55), minimum, 45_000_000);
    }
    let steady = window.limit;
    assert!((1 << 20..=3 << 19).contains(&steady));
    for _ in 0..6 {
        window.sample(D::from_millis(100), minimum, 45_000_000);
    }
    assert_eq!(steady, window.limit);
    // A single slow sample during an otherwise busy period is not a new rate.
    window.sample(D::from_millis(30), minimum, 82_000_000);
    window.sample(D::from_millis(30), minimum, 20_000_000);
    assert!(window.limit > steady);
}
