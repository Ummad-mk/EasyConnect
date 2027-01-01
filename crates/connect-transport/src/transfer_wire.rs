//! Streaming EasyDrop file transfer over QUIC unidirectional streams with recycled buffer
//! pools, overlapped BLAKE3 verification, bounded parallel streams, resume, and staging cleanup.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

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

/// Snapshot of Quinn path/transport counters captured right after a transfer completes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuicStatsSnapshot {
    pub rtt_ms: u64,
    pub cwnd_kb: u64,
    pub lost_packets: u64,
    pub sent_packets: u64,
    pub congestion_events: u64,
}

impl QuicStatsSnapshot {
    pub fn from_conn(conn: &quinn::Connection) -> Self {
        let s = conn.stats();
        Self {
            rtt_ms: s.path.rtt.as_millis() as u64,
            cwnd_kb: s.path.cwnd / 1024,
            lost_packets: s.path.lost_packets,
            sent_packets: s.path.sent_packets,
            congestion_events: s.path.congestion_events,
        }
    }
}

/// Tunable pipeline parameters for controlled benchmark sweeps (streams, chunk size, buffer pool depth).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PipelineTuning {
    pub max_parallel: usize,
    pub chunk_size: usize,
    pub pipe_depth: usize,
}

impl Default for PipelineTuning {
    fn default() -> Self {
        Self {
            max_parallel: MAX_PARALLEL_STREAMS,
            chunk_size: CHUNK_SIZE,
            pipe_depth: PIPE_DEPTH,
        }
    }
}

/// Privacy-safe stage timing metrics for an outgoing EasyDrop transfer (no names or paths).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransferTimings {
    pub bytes_sent: u64,
    pub resumed_bytes: u64,
    pub offer_ms: u128,
    pub first_byte_ms: Option<u128>,
    pub last_byte_ms: u128,
    pub read_ms: u64,
    pub net_wait_ms: u64,
    pub per_sec_mbps: Vec<u32>,
    pub total_ms: u128,
    pub quic: QuicStatsSnapshot,
}

/// Privacy-safe stage timing metrics for an incoming EasyDrop transfer (no names or paths).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReceiveTimings {
    pub bytes_received: u64,
    pub item_count: usize,
    pub first_read_ms: Option<u128>,
    pub last_write_ms: u128,
    pub recv_wait_ms: u64,
    pub disk_ms: u64,
    pub verify_ms: u128,
    pub publish_ms: u128,
    pub per_sec_mbps: Vec<u32>,
    pub total_ms: u128,
    pub quic: QuicStatsSnapshot,
}

/// Format per-second MB/s buckets compactly for logs and CSV (e.g. `62;48;59`).
pub fn format_per_sec(buckets: &[u32], sep: &str) -> String {
    buckets
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(sep)
}

/// Lightweight lock-free sampler that records aggregate MB/s every 1 second.
struct ThroughputSampler {
    progress: Arc<AtomicU64>,
    stop: Arc<tokio::sync::Notify>,
    handle: tokio::task::JoinHandle<Vec<u32>>,
}

impl ThroughputSampler {
    fn start() -> Self {
        let progress = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(tokio::sync::Notify::new());
        let p = progress.clone();
        let s = stop.clone();
        let handle = tokio::spawn(async move {
            let mut out = Vec::new();
            let mut prev = 0u64;
            let mut tick_start = Instant::now();
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        let cur = p.load(Ordering::Relaxed);
                        let delta = cur.saturating_sub(prev);
                        let secs = tick_start.elapsed().as_secs_f64().max(0.001);
                        if cur > 0 {
                            out.push(((delta as f64 / 1_000_000.0) / secs).round() as u32);
                        }
                        prev = cur;
                        tick_start = Instant::now();
                    }
                    _ = s.notified() => {
                        let elapsed = tick_start.elapsed();
                        let cur = p.load(Ordering::Relaxed);
                        let delta = cur.saturating_sub(prev);
                        if delta > 0 && (out.is_empty() || elapsed >= Duration::from_millis(200)) {
                            let secs = elapsed.as_secs_f64().max(0.001);
                            out.push(((delta as f64 / 1_000_000.0) / secs).round() as u32);
                        }
                        break;
                    }
                }
            }
            out
        });
        Self {
            progress,
            stop,
            handle,
        }
    }

    fn counter(&self) -> Arc<AtomicU64> {
        self.progress.clone()
    }

    async fn finish(self) -> Vec<u32> {
        self.stop.notify_one();
        self.handle.await.unwrap_or_default()
    }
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
    let tuning = PipelineTuning {
        max_parallel: max_concurrency,
        ..PipelineTuning::default()
    };
    send_sources_tuned(conn, transfer_id, items, sources, tuning).await
}

/// Send validated items with explicit [`PipelineTuning`] parameters for controlled benchmarks.
pub async fn send_sources_tuned(
    conn: &quinn::Connection,
    transfer_id: &str,
    items: &[TransferItem],
    sources: Vec<Option<TransferSource>>,
    tuning: PipelineTuning,
) -> Result<TransferTimings> {
    let start = Instant::now();
    let max_conc = tuning.max_parallel.clamp(1, 16);
    let chunk_size = tuning.chunk_size.clamp(64 * 1024, 4 * 1024 * 1024);
    let pipe_depth = tuning.pipe_depth.clamp(1, 8);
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
    let mut read_ms = 0u64;
    let mut net_wait_ms = 0u64;
    let sampler = ThroughputSampler::start();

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
            let (hash, sent, item_first_ms, item_read_ms, item_net_ms) = res?;
            hashes[done_idx] = hash;
            bytes_sent = bytes_sent.saturating_add(sent);
            read_ms = read_ms.max(item_read_ms);
            net_wait_ms = net_wait_ms.max(item_net_ms);
            if let Some(ms) = item_first_ms {
                first_byte_ms = Some(first_byte_ms.map_or(ms, |prev| prev.min(ms)));
            }
        }

        let conn_c = conn.clone();
        let tx_id = transfer_id.to_string();
        let size = item.size;
        let progress = sampler.counter();
        join_set.spawn(async move {
            let res = stream_one_file(
                &conn_c,
                &tx_id,
                idx as u32,
                size,
                offset,
                src,
                chunk_size,
                pipe_depth,
                progress,
                start,
            )
            .await;
            (idx, res)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        let (done_idx, res) =
            joined.map_err(|e| ConnectError::Transport(format!("send worker panic: {e}")))?;
        let (hash, sent, item_first_ms, item_read_ms, item_net_ms) = res?;
        hashes[done_idx] = hash;
        bytes_sent = bytes_sent.saturating_add(sent);
        read_ms = read_ms.max(item_read_ms);
        net_wait_ms = net_wait_ms.max(item_net_ms);
        if let Some(ms) = item_first_ms {
            first_byte_ms = Some(first_byte_ms.map_or(ms, |prev| prev.min(ms)));
        }
    }
    let last_byte_ms = start.elapsed().as_millis();
    let per_sec_mbps = sampler.finish().await;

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
                read_ms,
                net_wait_ms,
                per_sec_mbps,
                total_ms: start.elapsed().as_millis(),
                quic: QuicStatsSnapshot::from_conn(conn),
            };
            tracing::info!(
                target: "easydrop_perf",
                bytes_sent = timings.bytes_sent,
                resumed_bytes = timings.resumed_bytes,
                offer_ms = timings.offer_ms,
                first_byte_ms = ?timings.first_byte_ms,
                last_byte_ms = timings.last_byte_ms,
                total_ms = timings.total_ms,
                rtt_ms = timings.quic.rtt_ms,
                cwnd_kb = timings.quic.cwnd_kb,
                lost_packets = timings.quic.lost_packets,
                congestion_events = timings.quic.congestion_events,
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

/// Pipelined single-file sender with a recycled bounded buffer pool (zero steady-state allocs).
#[allow(clippy::too_many_arguments)]
async fn stream_one_file(
    conn: &quinn::Connection,
    transfer_id: &str,
    item_index: u32,
    expected_size: u64,
    offset: u64,
    src: TransferSource,
    target_chunk_size: usize,
    target_pipe_depth: usize,
    progress: Arc<AtomicU64>,
    start: Instant,
) -> Result<(String, u64, Option<u128>, u64, u64)> {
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

    let chunk_cap = expected_size.max(1).min(target_chunk_size as u64) as usize;
    let pool_slots = if expected_size <= target_chunk_size as u64 {
        1
    } else {
        target_pipe_depth
    };
    let (data_tx, mut data_rx) = mpsc::channel::<Vec<u8>>(pool_slots);
    let (free_tx, mut free_rx) = mpsc::channel::<Vec<u8>>(pool_slots);
    for _ in 0..pool_slots {
        let _ = free_tx.try_send(vec![0u8; chunk_cap]);
    }

    let reader_handle = tokio::task::spawn_blocking(move || -> Result<(String, u64)> {
        let mut file = match src {
            TransferSource::Path(p) => File::open(p)?,
            TransferSource::OpenFile(mut f) => {
                let _ = f.seek(SeekFrom::Start(0));
                f
            }
        };
        let mut hasher = blake3::Hasher::new();
        let mut read_ns = 0u128;

        if offset > 0 {
            let mut prefix_buf = vec![0u8; chunk_cap];
            let mut remaining = offset;
            while remaining > 0 {
                let to_read = (remaining as usize).min(prefix_buf.len());
                let t0 = Instant::now();
                let n = file.read(&mut prefix_buf[..to_read])?;
                read_ns += t0.elapsed().as_nanos();
                if n == 0 {
                    return Err(ConnectError::Protocol(
                        "source file truncated during resume".into(),
                    ));
                }
                hasher.update(&prefix_buf[..n]);
                remaining -= n as u64;
            }
        }

        while let Some(mut chunk) = free_rx.blocking_recv() {
            chunk.resize(chunk_cap, 0);
            let t0 = Instant::now();
            let n = file.read(&mut chunk)?;
            read_ns += t0.elapsed().as_nanos();
            if n == 0 {
                break;
            }
            chunk.truncate(n);
            hasher.update(&chunk);
            if data_tx.blocking_send(chunk).is_err() {
                break;
            }
        }
        Ok((hasher.finalize().to_hex().to_string(), (read_ns / 1_000_000) as u64))
    });

    let mut sent = 0u64;
    let mut first_byte_ms: Option<u128> = None;
    let mut net_ns = 0u128;
    while let Some(chunk) = data_rx.recv().await {
        let t0 = Instant::now();
        stream
            .write_all(&chunk)
            .await
            .map_err(|e| ConnectError::Transport(format!("stream write: {e}")))?;
        net_ns += t0.elapsed().as_nanos();
        if first_byte_ms.is_none() {
            first_byte_ms = Some(start.elapsed().as_millis());
        }
        let n = chunk.len() as u64;
        sent = sent.saturating_add(n);
        progress.fetch_add(n, Ordering::Relaxed);
        let _ = free_tx.try_send(chunk);
    }
    drop(free_tx);
    stream
        .finish()
        .map_err(|e| ConnectError::Transport(format!("stream finish: {e}")))?;

    let (hash, read_ms) = reader_handle
        .await
        .map_err(|e| ConnectError::Transport(format!("reader task join: {e}")))??;
    Ok((hash, sent, first_byte_ms, read_ms, (net_ns / 1_000_000) as u64))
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
    receive_transfer_tuned(conn, dest_root, approve, PipelineTuning::default()).await
}

/// Receive an incoming transfer with explicit [`PipelineTuning`] parameters for benchmarks.
pub async fn receive_transfer_tuned<F>(
    conn: &quinn::Connection,
    dest_root: &Path,
    approve: F,
    tuning: PipelineTuning,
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
        tuning,
        start,
    )
    .await
}

/// Process an already-read [`TransferOffer`] and return stage timings for telemetry/CSV logging.
pub async fn receive_transfer_offer_with_timings<F>(
    conn: &quinn::Connection,
    ctrl_send: quinn::SendStream,
    ctrl_recv: quinn::RecvStream,
    offer: TransferOffer,
    dest_root: &Path,
    approve: F,
) -> Result<(String, u64, usize, ReceiveTimings)>
where
    F: FnOnce(&TransferOffer) -> bool,
{
    receive_transfer_offer_timed(
        conn,
        ctrl_send,
        ctrl_recv,
        offer,
        dest_root,
        approve,
        PipelineTuning::default(),
        Instant::now(),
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
        PipelineTuning::default(),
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
    tuning: PipelineTuning,
    start: Instant,
) -> Result<(String, u64, usize, ReceiveTimings)>
where
    F: FnOnce(&TransferOffer) -> bool,
{
    let max_conc = tuning.max_parallel.clamp(1, 16);
    let chunk_size = tuning.chunk_size.clamp(64 * 1024, 4 * 1024 * 1024);
    let pipe_depth = tuning.pipe_depth.clamp(1, 8);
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
    let mut recv_wait_ms = 0u64;
    let mut disk_ms = 0u64;
    let sampler = ThroughputSampler::start();
    let mut join_set = tokio::task::JoinSet::new();

    for _ in 0..expected_files {
        // Keep active receive workers bounded so 1,000+ file batches stay flat in memory.
        while join_set.len() >= max_conc {
            let Some(joined) = join_set.join_next().await else {
                break;
            };
            let (done_idx, res) = joined
                .map_err(|e| ConnectError::Transport(format!("receive worker panic: {e}")))?;
            let (hash, item_first_ms, item_recv_ms, item_disk_ms) = res?;
            computed_hashes[done_idx] = Some(hash);
            recv_wait_ms = recv_wait_ms.max(item_recv_ms);
            disk_ms = disk_ms.max(item_disk_ms);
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
        let progress = sampler.counter();
        join_set.spawn(async move {
            let res = receive_one_file(
                recv,
                stage,
                offset,
                expected_size,
                chunk_size,
                pipe_depth,
                progress,
                start,
            )
            .await;
            (idx, res)
        });
    }

    while let Some(joined) = join_set.join_next().await {
        let (done_idx, res) =
            joined.map_err(|e| ConnectError::Transport(format!("receive worker panic: {e}")))?;
        let (hash, item_first_ms, item_recv_ms, item_disk_ms) = res?;
        computed_hashes[done_idx] = Some(hash);
        recv_wait_ms = recv_wait_ms.max(item_recv_ms);
        disk_ms = disk_ms.max(item_disk_ms);
        if let Some(ms) = item_first_ms {
            first_read_ms = Some(first_read_ms.map_or(ms, |prev| prev.min(ms)));
        }
    }
    let last_write_ms = start.elapsed().as_millis();
    let per_sec_mbps = sampler.finish().await;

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
        recv_wait_ms,
        disk_ms,
        verify_ms,
        publish_ms,
        per_sec_mbps,
        total_ms: start.elapsed().as_millis(),
        quic: QuicStatsSnapshot::from_conn(conn),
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
        rtt_ms = timings.quic.rtt_ms,
        cwnd_kb = timings.quic.cwnd_kb,
        lost_packets = timings.quic.lost_packets,
        congestion_events = timings.quic.congestion_events,
        "receive complete"
    );

    Ok((offer.transfer_id, total_bytes, offer.items.len(), timings))
}

/// Pipelined single-file receiver with recycled buffer pool and inline BLAKE3 hashing.
#[allow(clippy::too_many_arguments)]
async fn receive_one_file(
    mut recv: quinn::RecvStream,
    stage: PathBuf,
    offset: u64,
    expected_size: u64,
    target_chunk_size: usize,
    target_pipe_depth: usize,
    progress: Arc<AtomicU64>,
    start: Instant,
) -> Result<(String, Option<u128>, u64, u64)> {
    let chunk_cap = expected_size.max(1).min(target_chunk_size as u64) as usize;
    let pool_slots = if expected_size <= target_chunk_size as u64 {
        1
    } else {
        target_pipe_depth
    };
    let (data_tx, mut data_rx) = mpsc::channel::<Vec<u8>>(pool_slots);
    let (free_tx, mut free_rx) = mpsc::channel::<Vec<u8>>(pool_slots);
    for _ in 0..pool_slots {
        let _ = free_tx.try_send(vec![0u8; chunk_cap]);
    }

    let stage_c = stage.clone();
    let writer_handle = tokio::task::spawn_blocking(move || -> Result<(String, u64)> {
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
        let mut disk_ns = 0u128;
        while let Some(chunk) = data_rx.blocking_recv() {
            if let Some(h) = hasher.as_mut() {
                h.update(&chunk);
            }
            let t0 = Instant::now();
            file.write_all(&chunk)?;
            disk_ns += t0.elapsed().as_nanos();
            let _ = free_tx.try_send(chunk);
        }
        let t0 = Instant::now();
        file.flush()?;
        disk_ns += t0.elapsed().as_nanos();
        drop(file);

        let hash = match hasher {
            Some(h) => h.finalize().to_hex().to_string(),
            None => blake3_file(&stage_c)?,
        };
        Ok((hash, (disk_ns / 1_000_000) as u64))
    });

    let mut received = offset;
    let mut first_read_ms: Option<u128> = None;
    let mut recv_ns = 0u128;
    while let Some(mut buf) = free_rx.recv().await {
        buf.resize(chunk_cap, 0);
        let mut filled = 0usize;
        while filled < buf.len() {
            let t0 = Instant::now();
            let read_res = recv
                .read(&mut buf[filled..])
                .await
                .map_err(|e| ConnectError::Transport(format!("stream read: {e}")))?;
            recv_ns += t0.elapsed().as_nanos();
            match read_res {
                Some(0) | None => break,
                Some(n) => {
                    if first_read_ms.is_none() {
                        first_read_ms = Some(start.elapsed().as_millis());
                    }
                    filled += n;
                    progress.fetch_add(n as u64, Ordering::Relaxed);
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
        if data_tx.send(buf).await.is_err() {
            break;
        }
    }
    drop(data_tx);

    let (hash, disk_ms) = writer_handle
        .await
        .map_err(|e| ConnectError::Transport(format!("writer task join: {e}")))??;

    if received != expected_size {
        let _ = std::fs::remove_file(&stage);
        return Err(ConnectError::Protocol(format!(
            "short file transfer: received {received} bytes, expected {expected_size}"
        )));
    }
    Ok((hash, first_read_ms, (recv_ns / 1_000_000) as u64, disk_ms))
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
