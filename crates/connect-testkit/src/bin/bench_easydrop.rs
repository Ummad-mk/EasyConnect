//! Release-mode loopback benchmark harness for EasyDrop (Step 0 of the 3-4x speed plan).
//!
//! Run with: `cargo run --release -p connect-testkit --bin bench_easydrop`

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use connect_identity::Identity;
use connect_transfer::{blake3_file, collect_sources};
use connect_transport::{Connection, TransportEndpoint, transfer_wire};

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

async fn run_batch_case(
    label: &str,
    files: &[PathBuf],
    tx_id: &str,
    reuse_conn: Option<(&Connection, &Connection)>,
    id_a: Arc<Identity>,
    id_b: Arc<Identity>,
) -> (u128, u128, u128, u128, u64) {
    let dst = tempfile::tempdir().unwrap();
    let dst_path = dst.path().to_path_buf();
    let (items, sources) = collect_sources(files).unwrap();
    let total_bytes: u64 = items.iter().filter(|i| !i.dir).map(|i| i.size).sum();

    let t_start = Instant::now();
    if let Some((srv_conn, cli_conn)) = reuse_conn {
        let srv_c = srv_conn.clone();
        let recv_task = tokio::spawn(async move {
            transfer_wire::receive_transfer_timed(&srv_c, &dst_path, |_| true)
                .await
                .unwrap()
        });
        let tx = transfer_wire::send_transfer_timed(cli_conn, tx_id, &items, &sources)
            .await
            .unwrap();
        let (_, _, _, rx) = recv_task.await.unwrap();
        let wall_ms = t_start.elapsed().as_millis();
        print_row(label, total_bytes, files.len(), wall_ms, &tx, &rx);
        (wall_ms, tx.last_byte_ms, rx.verify_ms, rx.publish_ms, total_bytes)
    } else {
        let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
        let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
        let addr_a = ep_a.local_addr().unwrap();
        let recv_task = tokio::spawn(async move {
            let (conn, _) = ep_a.accept().await.unwrap().unwrap();
            let res = transfer_wire::receive_transfer_timed(&conn, &dst_path, |_| true)
                .await
                .unwrap();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
            ep_a.close();
            res
        });
        let (conn, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
        let tx = transfer_wire::send_transfer_timed(&conn, tx_id, &items, &sources)
            .await
            .unwrap();
        conn.close(0u32.into(), b"done");
        ep_b.wait_idle().await;
        let (_, _, _, rx) = recv_task.await.unwrap();
        let wall_ms = t_start.elapsed().as_millis();
        print_row(label, total_bytes, files.len(), wall_ms, &tx, &rx);
        (wall_ms, tx.last_byte_ms, rx.verify_ms, rx.publish_ms, total_bytes)
    }
}

fn print_row(
    label: &str,
    total_bytes: u64,
    count: usize,
    wall_ms: u128,
    tx: &transfer_wire::TransferTimings,
    rx: &transfer_wire::ReceiveTimings,
) {
    let mb = total_bytes as f64 / 1_000_000.0;
    let mbps = if wall_ms > 0 {
        mb / (wall_ms as f64 / 1000.0)
    } else {
        0.0
    };
    let fps = if wall_ms > 0 {
        count as f64 / (wall_ms as f64 / 1000.0)
    } else {
        0.0
    };
    println!(
        "| {label:<28} | {mb:>7.2} MB | {count:>4} | {wall_ms:>5} ms | {mbps:>7.1} MB/s | {fps:>6.1} f/s | last_w={:>4} ms | verify={:>4} ms | pub={:>2} ms | first={:?} ms |",
        rx.last_write_ms, rx.verify_ms, rx.publish_ms, tx.first_byte_ms
    );
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let src = tempfile::tempdir().unwrap();
    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());

    println!("Generating benchmark fixtures in temp dir...");
    let photo_5m = make_file(src.path(), "photo_5m.bin", 5_000_000);
    let video_250m = make_file(src.path(), "video_250m.bin", 250_000_000);

    let photos_dir = src.path().join("photos50");
    std::fs::create_dir_all(&photos_dir).unwrap();
    let photos_50: Vec<PathBuf> = (0..50)
        .map(|i| make_file(&photos_dir, &format!("img_{i:02}.jpg"), 5_000_000))
        .collect();

    let small_dir = src.path().join("small1000");
    std::fs::create_dir_all(&small_dir).unwrap();
    let small_1000: Vec<PathBuf> = (0..1000)
        .map(|i| make_file(&small_dir, &format!("f_{i:04}.dat"), 100_000))
        .collect();

    // Standalone BLAKE3 disk+hash ceiling on 250 MB file
    let b3_start = Instant::now();
    let _ = blake3_file(&video_250m).unwrap();
    let b3_ms = b3_start.elapsed().as_millis();
    let b3_mbps = 250.0 / (b3_ms.max(1) as f64 / 1000.0);
    println!("Standalone BLAKE3 read+hash (250 MB): {b3_ms} ms ({b3_mbps:.1} MB/s)\n");

    println!("| Workload                     |       Size |  Cnt |     Wall |     Rate    |  Files/s  | last_w    | verify    | pub    | first       |");
    println!("|------------------------------|------------|------|----------|-------------|-----------|-----------|-----------|--------|-------------|");

    // 1. 5 MB cold (fresh endpoint + handshake)
    run_batch_case("5MB photo (cold)", std::slice::from_ref(&photo_5m), "b-5m-cold", None, id_a.clone(), id_b.clone()).await;

    // 2. 5 MB warm (reused QUIC connection — sequential offers!)
    let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
    let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
    let addr_a = ep_a.local_addr().unwrap();
    let srv_accept = tokio::spawn(async move { ep_a.accept().await.unwrap().unwrap().0 });
    let (cli_conn, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    let srv_conn = srv_accept.await.unwrap();
    run_batch_case("5MB photo (warm)", std::slice::from_ref(&photo_5m), "b-5m-warm", Some((&srv_conn, &cli_conn)), id_a.clone(), id_b.clone()).await;
    cli_conn.close(0u32.into(), b"done");
    ep_b.wait_idle().await;

    // 3. 50 x 5 MB photos (250 MB) single batch offer
    run_batch_case("50x5MB photos (batch)", &photos_50, "b-50p-batch", None, id_a.clone(), id_b.clone()).await;

    // 4. 250 MB single video
    run_batch_case("250MB single video", &[video_250m], "b-250m-vid", None, id_a.clone(), id_b.clone()).await;

    // 5. 1,000 x 100 KB small files (100 MB) batch
    run_batch_case("1000x100KB small files", &small_1000, "b-1000s", None, id_a, id_b).await;
}
