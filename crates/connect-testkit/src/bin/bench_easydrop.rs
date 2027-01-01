//! Release-mode loopback benchmark harness for EasyDrop (120 MB/s plan, Sections 2 & 3).
//!
//! Run with:
//!   `cargo run --release -p connect-testkit --bin bench_easydrop`
//!   `cargo run --release -p connect-testkit --bin bench_easydrop -- --sweep`

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use connect_identity::Identity;
use connect_transfer::{blake3_file, collect_sources};
use connect_transport::transfer_wire::{PipelineTuning, QuicStatsSnapshot};
use connect_transport::{CongestionProfile, Connection, TransportEndpoint, transfer_wire};

fn make_file(dir: &std::path::Path, name: &str, bytes: usize) -> PathBuf {
    let path = dir.join(name);
    let mut data = vec![0u8; bytes];
    let mut state = bytes as u64 ^ 0x9e37_79b9_7f4a_7c15;
    for chunk in data.chunks_mut(8) {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let b = state.to_le_bytes();
        chunk.copy_from_slice(&b[..chunk.len()]);
    }
    std::fs::write(&path, data).unwrap();
    path
}

/// Pure encrypted in-memory QUIC throughput test (zero disk I/O, zero BLAKE3).
/// Isolates Quinn + TLS 1.3 + UDP loopback ceiling across congestion profiles & stream counts.
async fn run_in_memory_quic(
    profile: CongestionProfile,
    streams: usize,
    total_bytes: usize,
    chunk_size: usize,
    id_a: Arc<Identity>,
    id_b: Arc<Identity>,
) {
    let ep_a =
        TransportEndpoint::bind_with_profile("127.0.0.1:0".parse().unwrap(), id_a.clone(), profile)
            .unwrap();
    let ep_b =
        TransportEndpoint::bind_with_profile("127.0.0.1:0".parse().unwrap(), id_b.clone(), profile)
            .unwrap();
    let addr_a = ep_a.local_addr().unwrap();

    let per_stream = total_bytes / streams;
    let payload = Arc::new(vec![0x5Au8; chunk_size]);

    let srv_task = tokio::spawn(async move {
        let (conn, _) = ep_a.accept().await.unwrap().unwrap();
        let mut js = tokio::task::JoinSet::new();
        for _ in 0..streams {
            let mut recv = conn.accept_uni().await.unwrap();
            js.spawn(async move {
                let mut buf = vec![0u8; chunk_size];
                let mut got = 0usize;
                while let Some(n) = recv.read(&mut buf).await.unwrap() {
                    got += n;
                }
                got
            });
        }
        let mut total = 0usize;
        while let Some(r) = js.join_next().await {
            total += r.unwrap();
        }
        let stats = QuicStatsSnapshot::from_conn(&conn);
        conn.close(0u32.into(), b"done");
        ep_a.close();
        (total, stats)
    });

    let (conn, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    let t0 = Instant::now();
    let mut js = tokio::task::JoinSet::new();
    for _ in 0..streams {
        let mut send = conn.open_uni().await.unwrap();
        let p = payload.clone();
        js.spawn(async move {
            let mut left = per_stream;
            while left > 0 {
                let n = left.min(p.len());
                send.write_all(&p[..n]).await.unwrap();
                left -= n;
            }
            send.finish().unwrap();
        });
    }
    while let Some(r) = js.join_next().await {
        r.unwrap();
    }
    let (rx_total, _rx_stats) = srv_task.await.unwrap();
    let wall_ms = t0.elapsed().as_millis();
    let tx_stats = QuicStatsSnapshot::from_conn(&conn);
    conn.close(0u32.into(), b"done");
    let _ = tokio::time::timeout(std::time::Duration::from_millis(500), ep_b.wait_idle()).await;

    let mb = rx_total as f64 / 1_000_000.0;
    let mbps = mb / (wall_ms.max(1) as f64 / 1000.0);
    let prof_name = match profile {
        CongestionProfile::Bbr => "BBR  ",
        CongestionProfile::Cubic => "CUBIC",
    };
    println!(
        "| mem {prof_name} {streams}s {:>4}KiB | {mb:>7.2} MB | {wall_ms:>5} ms | {mbps:>7.1} MB/s | rtt={:>2}ms cwnd={:>5}KB lost={:>3} cong={:>3} |",
        chunk_size / 1024,
        tx_stats.rtt_ms,
        tx_stats.cwnd_kb,
        tx_stats.lost_packets,
        tx_stats.congestion_events,
    );
}

#[allow(clippy::too_many_arguments)]
async fn run_batch_case(
    label: &str,
    files: &[PathBuf],
    tx_id: &str,
    reuse_conn: Option<(&Connection, &Connection)>,
    tuning: PipelineTuning,
    profile: CongestionProfile,
    id_a: Arc<Identity>,
    id_b: Arc<Identity>,
) {
    let dst = tempfile::tempdir().unwrap();
    let dst_path = dst.path().to_path_buf();
    let (items, sources) = collect_sources(files).unwrap();
    let total_bytes: u64 = items.iter().filter(|i| !i.dir).map(|i| i.size).sum();

    let t_start = Instant::now();
    let (outcome_ms, teardown_ms, tx, rx) = if let Some((srv_conn, cli_conn)) = reuse_conn {
        let srv_c = srv_conn.clone();
        let recv_task = tokio::spawn(async move {
            transfer_wire::receive_transfer_tuned(&srv_c, &dst_path, |_| true, tuning)
                .await
                .unwrap()
        });
        let wrapped = sources
            .into_iter()
            .map(|o| o.map(transfer_wire::TransferSource::Path))
            .collect();
        let tx = transfer_wire::send_sources_tuned(cli_conn, tx_id, &items, wrapped, tuning)
            .await
            .unwrap();
        let outcome_ms = t_start.elapsed().as_millis();
        let (_, _, _, rx) = recv_task.await.unwrap();
        (outcome_ms, 0u128, tx, rx)
    } else {
        let ep_a = TransportEndpoint::bind_with_profile(
            "127.0.0.1:0".parse().unwrap(),
            id_a.clone(),
            profile,
        )
        .unwrap();
        let ep_b = TransportEndpoint::bind_with_profile(
            "127.0.0.1:0".parse().unwrap(),
            id_b.clone(),
            profile,
        )
        .unwrap();
        let addr_a = ep_a.local_addr().unwrap();
        let recv_task = tokio::spawn(async move {
            let (conn, _) = ep_a.accept().await.unwrap().unwrap();
            let res = transfer_wire::receive_transfer_tuned(&conn, &dst_path, |_| true, tuning)
                .await
                .unwrap();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
            ep_a.close();
            res
        });
        let (conn, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
        let wrapped = sources
            .into_iter()
            .map(|o| o.map(transfer_wire::TransferSource::Path))
            .collect();
        let tx = transfer_wire::send_sources_tuned(&conn, tx_id, &items, wrapped, tuning)
            .await
            .unwrap();
        // Record verified outcome time BEFORE teardown!
        let outcome_ms = t_start.elapsed().as_millis();
        let t_td = Instant::now();
        conn.close(0u32.into(), b"done");
        ep_b.wait_idle().await;
        let (_, _, _, rx) = recv_task.await.unwrap();
        let teardown_ms = t_td.elapsed().as_millis();
        (outcome_ms, teardown_ms, tx, rx)
    };

    print_row(
        label,
        total_bytes,
        files.len(),
        outcome_ms,
        teardown_ms,
        &tx,
        &rx,
    );
}

fn print_row(
    label: &str,
    total_bytes: u64,
    count: usize,
    outcome_ms: u128,
    teardown_ms: u128,
    tx: &transfer_wire::TransferTimings,
    rx: &transfer_wire::ReceiveTimings,
) {
    let mb = total_bytes as f64 / 1_000_000.0;
    let mbps = mb / (outcome_ms.max(1) as f64 / 1000.0);
    let fps = count as f64 / (outcome_ms.max(1) as f64 / 1000.0);
    println!(
        "| {label:<26} | {mb:>7.2} MB | {count:>4} | {outcome_ms:>5} ms (td {teardown_ms:>2}) | {mbps:>7.1} MB/s | {fps:>6.1} f/s | w={:>4} v={:>3} p={:>3} | rtt={:>2} cwnd={:>5}K lost={:>2} |",
        rx.last_write_ms,
        rx.verify_ms,
        rx.publish_ms,
        tx.quic.rtt_ms,
        tx.quic.cwnd_kb,
        tx.quic.lost_packets,
    );
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let sweep = std::env::args().any(|a| a == "--sweep");
    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());

    println!("=== 1. In-memory encrypted QUIC ceiling (256 MB, zero disk, zero BLAKE3) ===");
    println!("| Config                  |       Size |     Wall |     Rate    | Path stats                                |");
    println!("|-------------------------|------------|----------|-------------|-------------------------------------------|");
    let mem_profiles = [CongestionProfile::Bbr, CongestionProfile::Cubic];
    let mem_streams = if sweep { vec![1, 2, 4, 8] } else { vec![1, 4] };
    for prof in mem_profiles {
        for &streams in &mem_streams {
            run_in_memory_quic(
                prof,
                streams,
                256_000_000,
                512 * 1024,
                id_a.clone(),
                id_b.clone(),
            )
            .await;
        }
    }

    let src = tempfile::tempdir().unwrap();
    println!("\nGenerating disk benchmark fixtures...");
    let photo_5m = make_file(src.path(), "photo_5m.bin", 5_000_000);
    let video_250m = make_file(src.path(), "video_250m.bin", 250_000_000);
    let photos_dir = src.path().join("photos50");
    std::fs::create_dir_all(&photos_dir).unwrap();
    let photos_50: Vec<PathBuf> = (0..50)
        .map(|i| make_file(&photos_dir, &format!("img_{i:02}.jpg"), 5_000_000))
        .collect();

    let b3_start = Instant::now();
    let _ = blake3_file(&video_250m).unwrap();
    let b3_ms = b3_start.elapsed().as_millis();
    let b3_mbps = 250.0 / (b3_ms.max(1) as f64 / 1000.0);
    println!("Standalone BLAKE3 read+hash (250 MB): {b3_ms} ms ({b3_mbps:.1} MB/s)\n");

    println!("=== 2. End-to-end EasyDrop (outcome_ms separate from teardown td) ===");
    println!("| Workload                   |       Size |  Cnt |  Outcome (td)   |     Rate    |  Files/s  | w / v / p (ms)  | Path stats                 |");
    println!("|----------------------------|------------|------|-----------------|-------------|-----------|-----------------|----------------------------|");

    if sweep {
        // Sweep 50 x 5 MB photos: streams x chunk_size x depth
        for &(streams, chunk_kb, depth) in &[
            (1, 512, 4),
            (2, 512, 4),
            (4, 128, 4),
            (4, 256, 4),
            (4, 512, 2),
            (4, 512, 4),
            (4, 1024, 4),
            (8, 512, 4),
        ] {
            let tuning = PipelineTuning {
                max_parallel: streams,
                chunk_size: chunk_kb * 1024,
                pipe_depth: depth,
            };
            let label = format!("50x5M {streams}s {chunk_kb}K d{depth}");
            run_batch_case(
                &label,
                &photos_50,
                &format!("sw-{streams}-{chunk_kb}-{depth}"),
                None,
                tuning,
                CongestionProfile::Bbr,
                id_a.clone(),
                id_b.clone(),
            )
            .await;
        }
    } else {
        let def = PipelineTuning::default();
        run_batch_case(
            "5MB photo (cold)",
            std::slice::from_ref(&photo_5m),
            "b-5m-cold",
            None,
            def,
            CongestionProfile::Bbr,
            id_a.clone(),
            id_b.clone(),
        )
        .await;

        let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
        let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
        let addr_a = ep_a.local_addr().unwrap();
        let srv_accept = tokio::spawn(async move { ep_a.accept().await.unwrap().unwrap().0 });
        let (cli_conn, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
        let srv_conn = srv_accept.await.unwrap();
        run_batch_case(
            "5MB photo (warm)",
            std::slice::from_ref(&photo_5m),
            "b-5m-warm",
            Some((&srv_conn, &cli_conn)),
            def,
            CongestionProfile::Bbr,
            id_a.clone(),
            id_b.clone(),
        )
        .await;
        cli_conn.close(0u32.into(), b"done");
        ep_b.wait_idle().await;

        run_batch_case(
            "50x5MB photos (BBR)",
            &photos_50,
            "b-50p-bbr",
            None,
            def,
            CongestionProfile::Bbr,
            id_a.clone(),
            id_b.clone(),
        )
        .await;
        run_batch_case(
            "250MB video (BBR)",
            &[video_250m],
            "b-250m-bbr",
            None,
            def,
            CongestionProfile::Bbr,
            id_a.clone(),
            id_b.clone(),
        )
        .await;
    }
}
