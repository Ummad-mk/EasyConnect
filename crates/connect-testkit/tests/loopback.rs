//! End-to-end loopback security & EasyDrop transfer tests over real QUIC / mTLS 1.3.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use connect_clipboard::{PendingClipboardQueue, build_text_event};
use connect_core::{Capability, ConnectError, DeviceOs, PermissionDecision, PermissionPolicy};
use connect_identity::{Identity, InviteRegistry, PairingInvite};
use connect_protocol::{
    FileHeader, MAX_CONTROL_FRAME, MAX_FRAME, Message, TransferDone, TransferItem, TransferOffer,
    read_frame, write_frame,
};
use connect_storage::Store;
use connect_transfer::{blake3_file, collect_sources, staging_path_for};
use connect_transport::{
    IncomingPayload, SessionCoordinator, TransportEndpoint, clipboard_wire, pairing,
    receive_incoming, transfer_wire,
};

#[tokio::test]
async fn digits_gate_invite_and_preserve_channel_verification() {
    let a = Arc::new(Identity::generate().unwrap());
    let b = Arc::new(Identity::generate().unwrap());
    let host = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), a.clone()).unwrap();
    let client = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), b.clone()).unwrap();
    let addr = host.local_addr().unwrap();
    let code = pairing::generate_join_code().unwrap();
    assert_eq!(code.len(), 8);
    assert!(code.bytes().all(|n| n.is_ascii_digit()));
    let host_task = tokio::spawn(async move {
        let invite =
            PairingInvite::generate(a.fingerprint.clone(), addr, "Desktop".into(), 60).unwrap();
        let (bad, _) = host.accept().await.unwrap().unwrap();
        assert!(
            !pairing::accept_code(&bad, "00123456", &invite)
                .await
                .unwrap()
        );
        let (conn, fp) = host.accept().await.unwrap().unwrap();
        assert!(
            pairing::accept_code(&conn, "00123456", &invite)
                .await
                .unwrap()
        );
        let mut registry = InviteRegistry::default();
        registry.register(invite);
        let peer = pairing::pair_as_responder_async(
            &conn,
            &a.fingerprint,
            "Desktop",
            &fp,
            &mut registry,
            |_, name| async move { name == "Mobile" },
        )
        .await
        .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        peer.verification_code
    });
    let (bad, fp) = client.connect(addr, None).await.unwrap();
    assert!(
        pairing::request_invite(&bad, "99999999", &fp)
            .await
            .is_err()
    );
    let (conn, fp) = client.connect(addr, None).await.unwrap();
    let invite = pairing::request_invite(&conn, "00123456", &fp)
        .await
        .unwrap();
    let peer =
        pairing::pair_as_initiator(&conn, &b.fingerprint, "Mobile", &invite, &fp, |_, name| {
            name == "Desktop"
        })
        .await
        .unwrap();
    conn.close(0u32.into(), b"done");
    assert_eq!(host_task.await.unwrap(), peer.verification_code);
}

#[tokio::test]
async fn valid_pairing_produces_matching_code_and_rejects_replay() {
    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());

    let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
    let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
    let addr_a = ep_a.local_addr().unwrap();

    let invite =
        PairingInvite::generate(id_a.fingerprint.clone(), addr_a, "Desk".into(), 60).unwrap();
    let invite_for_b = invite.clone();

    let mut reg = InviteRegistry::default();
    reg.register(invite.clone());

    let id_a_c = id_a.clone();
    let server = tokio::spawn(async move {
        let (conn, peer_fp) = ep_a.accept().await.unwrap().unwrap();
        let paired = pairing::pair_as_responder(
            &conn,
            &id_a_c.fingerprint,
            "Desk",
            &peer_fp,
            &mut reg,
            |_code, _name| true,
        )
        .await
        .unwrap();

        let replay = reg.verify_and_consume(&invite.invite_id, &invite.nonce);
        assert!(matches!(replay, Err(ConnectError::InviteReplayed)));
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        ep_a.close();
        paired
    });

    let (conn_b, fp_a) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    let paired_b = pairing::pair_as_initiator(
        &conn_b,
        &id_b.fingerprint,
        "Phone",
        &invite_for_b,
        &fp_a,
        |_code, _name| true,
    )
    .await
    .unwrap();
    conn_b.close(0u32.into(), b"done");
    ep_b.wait_idle().await;

    let paired_a = server.await.unwrap();
    assert_eq!(paired_a.verification_code, paired_b.verification_code);
    assert_eq!(paired_a.verification_code.len(), 6);
    assert_eq!(paired_a.fingerprint, id_b.fingerprint);
    assert_eq!(paired_b.fingerprint, id_a.fingerprint);
}

#[tokio::test]
async fn wrong_expected_fingerprint_is_rejected_before_pairing() {
    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());
    let id_attacker = Arc::new(Identity::generate().unwrap());

    let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
    let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
    let addr_a = ep_a.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let _ = ep_a.accept().await;
    });

    let err = ep_b
        .connect(addr_a, Some(&id_attacker.fingerprint))
        .await
        .unwrap_err();
    assert!(matches!(err, ConnectError::KeyMismatch { .. }));
    ep_b.close();
    let _ = server.await;
}

#[tokio::test]
async fn easydrop_transfer_verifies_integrity_and_handles_zero_byte_and_resume() {
    let src_dir = tempfile::tempdir().unwrap();
    let dst_dir = tempfile::tempdir().unwrap();

    let big_file = src_dir.path().join("payload.bin");
    let data: Vec<u8> = (0..(600 * 1024)).map(|i| (i % 251) as u8).collect();
    std::fs::write(&big_file, &data).unwrap();
    let zero_file = src_dir.path().join("empty.txt");
    std::fs::write(&zero_file, b"").unwrap();

    let expected_hash = blake3_file(&big_file).unwrap();

    let tx_id = "tx-resume-01";
    let partial = staging_path_for(dst_dir.path(), tx_id, "payload.bin");
    std::fs::create_dir_all(partial.parent().unwrap()).unwrap();
    std::fs::write(&partial, &data[..(200 * 1024)]).unwrap();

    let (items, sources) = collect_sources(&[big_file.clone(), zero_file.clone()]).unwrap();

    let id_sender = Arc::new(Identity::generate().unwrap());
    let id_recv = Arc::new(Identity::generate().unwrap());

    let store = Store::open_in_memory().unwrap();
    store
        .add_trusted_peer(
            &id_sender.device_id,
            "Sender",
            DeviceOs::Windows,
            &id_sender.fingerprint,
        )
        .unwrap();
    assert!(
        store
            .is_trusted_fingerprint(&id_sender.fingerprint)
            .unwrap()
    );

    let ep_recv = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_recv.clone()).unwrap();
    let ep_send =
        TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_sender.clone()).unwrap();
    let recv_addr = ep_recv.local_addr().unwrap();
    let dst_path = dst_dir.path().to_path_buf();

    let recv_task = tokio::spawn(async move {
        let (conn, sender_fp) = ep_recv.accept().await.unwrap().unwrap();
        let res = transfer_wire::receive_transfer(&conn, &sender_fp, &dst_path, |_| true)
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        ep_recv.close();
        res
    });

    let (conn, _) = ep_send
        .connect(recv_addr, Some(&id_recv.fingerprint))
        .await
        .unwrap();
    let bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let sources = sources
        .into_iter()
        .map(|path| path.map(transfer_wire::TransferSource::Path))
        .collect();
    let timings = transfer_wire::send_with_progress(
        &conn,
        tx_id,
        &items,
        sources,
        transfer_wire::MAX_PARALLEL_STREAMS,
        Some(bytes.clone()),
    )
    .await
    .unwrap();
    assert!(timings.bytes_sent > 0);
    assert_eq!(
        bytes.load(std::sync::atomic::Ordering::Relaxed),
        timings.bytes_sent
    );
    conn.close(0u32.into(), b"done");
    ep_send.wait_idle().await;

    let (got_id, _, count) = recv_task.await.unwrap();
    assert_eq!(got_id, tx_id);
    assert_eq!(count, 2);

    let received_big = dst_dir.path().join("payload.bin");
    let received_zero = dst_dir.path().join("empty.txt");
    assert_eq!(blake3_file(&received_big).unwrap(), expected_hash);
    assert_eq!(std::fs::metadata(&received_zero).unwrap().len(), 0);
}

#[tokio::test]
async fn corrupt_blake3_hash_fails_and_cleans_staging() {
    let dst_dir = tempfile::tempdir().unwrap();
    let id_sender = Arc::new(Identity::generate().unwrap());
    let id_recv = Arc::new(Identity::generate().unwrap());

    let ep_recv = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_recv.clone()).unwrap();
    let ep_send =
        TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_sender.clone()).unwrap();
    let recv_addr = ep_recv.local_addr().unwrap();
    let dst_path = dst_dir.path().to_path_buf();

    let recv_task = tokio::spawn(async move {
        let (conn, sender_fp) = ep_recv.accept().await.unwrap().unwrap();
        let err = transfer_wire::receive_transfer(&conn, &sender_fp, &dst_path, |_| true)
            .await
            .unwrap_err();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        ep_recv.close();
        err
    });

    let (conn, _) = ep_send
        .connect(recv_addr, Some(&id_recv.fingerprint))
        .await
        .unwrap();
    let (mut ctrl_send, mut ctrl_recv) = conn.open_bi().await.unwrap();
    let tx_id = "tx-corrupt-01";
    let offer = Message::TransferOffer(TransferOffer {
        transfer_id: tx_id.into(),
        items: vec![TransferItem {
            path: "secret.txt".into(),
            size: 11,
            dir: false,
            mtime_ms: None,
        }],
        total_bytes: 11,
        expires_at_unix: now_unix() + 60,
    });
    write_frame(&mut ctrl_send, &offer, MAX_FRAME)
        .await
        .unwrap();
    let _accept: Message = read_frame(&mut ctrl_recv, MAX_CONTROL_FRAME).await.unwrap();

    let mut uni = conn.open_uni().await.unwrap();
    write_frame(
        &mut uni,
        &FileHeader {
            transfer_id: tx_id.into(),
            item_index: 0,
            offset: 0,
        },
        MAX_CONTROL_FRAME,
    )
    .await
    .unwrap();
    uni.write_all(b"hello world").await.unwrap();
    uni.finish().unwrap();

    // Send a deliberately wrong BLAKE3 digest.
    write_frame(
        &mut ctrl_send,
        &Message::TransferDone(TransferDone {
            transfer_id: tx_id.into(),
            blake3_hashes: vec!["0".repeat(64)],
        }),
        MAX_FRAME,
    )
    .await
    .unwrap();
    let _ = ctrl_send.finish();
    let outcome: Message = read_frame(&mut ctrl_recv, MAX_CONTROL_FRAME).await.unwrap();
    assert!(matches!(outcome, Message::TransferOutcome(o) if !o.ok));
    conn.close(0u32.into(), b"done");
    ep_send.wait_idle().await;

    let err = recv_task.await.unwrap();
    assert!(matches!(err, ConnectError::IntegrityMismatch { .. }));
    assert!(!dst_dir.path().join("secret.txt").exists());
    assert!(!staging_path_for(dst_dir.path(), tx_id, "secret.txt").exists());
}

#[tokio::test]
async fn path_traversal_offer_is_rejected_over_quic() {
    let dst_dir = tempfile::tempdir().unwrap();
    let id_sender = Arc::new(Identity::generate().unwrap());
    let id_recv = Arc::new(Identity::generate().unwrap());

    let ep_recv = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_recv.clone()).unwrap();
    let ep_send =
        TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_sender.clone()).unwrap();
    let recv_addr = ep_recv.local_addr().unwrap();
    let dst_path = dst_dir.path().to_path_buf();

    let recv_task = tokio::spawn(async move {
        let (conn, sender_fp) = ep_recv.accept().await.unwrap().unwrap();
        let err = transfer_wire::receive_transfer(&conn, &sender_fp, &dst_path, |_| true)
            .await
            .unwrap_err();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        ep_recv.close();
        err
    });

    let (conn, _) = ep_send
        .connect(recv_addr, Some(&id_recv.fingerprint))
        .await
        .unwrap();
    let (mut ctrl_send, mut ctrl_recv) = conn.open_bi().await.unwrap();
    let offer = Message::TransferOffer(TransferOffer {
        transfer_id: "tx-evil-01".into(),
        items: vec![TransferItem {
            path: "../escape.txt".into(),
            size: 5,
            dir: false,
            mtime_ms: None,
        }],
        total_bytes: 5,
        expires_at_unix: now_unix() + 60,
    });
    write_frame(&mut ctrl_send, &offer, MAX_FRAME)
        .await
        .unwrap();
    let reply: Message = read_frame(&mut ctrl_recv, MAX_CONTROL_FRAME).await.unwrap();
    assert!(matches!(reply, Message::TransferReject(_)));
    conn.close(0u32.into(), b"done");
    ep_send.wait_idle().await;

    let err = recv_task.await.unwrap();
    assert!(matches!(err, ConnectError::UnsafePath(_)));
}

#[tokio::test]
async fn mid_session_revocation_closes_active_connection() {
    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());

    let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
    let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
    let addr_a = ep_a.local_addr().unwrap();

    let coordinator = Arc::new(SessionCoordinator::new());
    let coord_srv = coordinator.clone();
    let server = tokio::spawn(async move {
        let (conn, peer_fp) = ep_a.accept().await.unwrap().unwrap();
        let peer_id = peer_fp.device_id();
        coord_srv.register(peer_id.clone(), conn.clone());
        assert!(coord_srv.is_online(&peer_id));
        assert_eq!(coord_srv.active_peer_count(), 1);

        // Wait briefly, then revoke mid-session.
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let killed = coord_srv.revoke_and_close(&peer_id);
        assert_eq!(killed, 1);
        assert!(!coord_srv.is_online(&peer_id));
        assert_eq!(coord_srv.active_peer_count(), 0);
        ep_a.close();
    });

    let (conn_b, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    let close_reason = tokio::time::timeout(std::time::Duration::from_secs(2), conn_b.closed())
        .await
        .expect("client connection must close promptly on revocation");
    assert!(close_reason.to_string().contains("revoked"));
    ep_b.close();
    server.await.unwrap();
}

#[tokio::test]
async fn clipboard_denied_by_default_and_allowed_when_granted() {
    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());

    let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
    let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
    let addr_a = ep_a.local_addr().unwrap();

    // Case 1: default-deny policy rejects incoming clipboard over QUIC.
    let deny_srv = tokio::spawn({
        let ep = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
        let deny_addr = ep.local_addr().unwrap();
        let ep_client =
            TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
        let id_a_fp = id_a.fingerprint.clone();
        let id_b_dev = id_b.device_id.clone();
        async move {
            let s = tokio::spawn(async move {
                let (conn, _) = ep.accept().await.unwrap().unwrap();
                let res = clipboard_wire::receive_clipboard(
                    &conn,
                    &PermissionPolicy::minimal_after_pairing(),
                )
                .await;
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
                ep.close();
                res
            });
            let (conn, _) = ep_client.connect(deny_addr, Some(&id_a_fp)).await.unwrap();
            let (offer, data) = build_text_event(id_b_dev, "secret text", 60, false).unwrap();
            let send_err = clipboard_wire::send_clipboard(&conn, &offer, &data)
                .await
                .unwrap_err();
            assert!(matches!(send_err, ConnectError::PermissionDenied(_)));
            conn.close(0u32.into(), b"done");
            ep_client.wait_idle().await;
            let recv_err = s.await.unwrap().unwrap_err();
            assert!(matches!(recv_err, ConnectError::PermissionDenied(_)));
        }
    });
    deny_srv.await.unwrap();

    // Case 2: explicitly granted policy receives verified text and deduplicates replays.
    let allow_task = tokio::spawn(async move {
        let mut policy = PermissionPolicy::minimal_after_pairing();
        policy.set(Capability::ClipboardReceive, PermissionDecision::Allow);
        let (conn, _) = ep_a.accept().await.unwrap().unwrap();
        let item = clipboard_wire::receive_clipboard(&conn, &policy)
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        ep_a.close();
        item
    });

    let (conn_b, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    let (offer, data) =
        build_text_event(id_b.device_id.clone(), "shared snippet", 60, false).unwrap();
    clipboard_wire::send_clipboard(&conn_b, &offer, &data)
        .await
        .unwrap();
    conn_b.close(0u32.into(), b"done");
    ep_b.wait_idle().await;

    let item = allow_task.await.unwrap();
    assert_eq!(item.text, "shared snippet");
    let mut queue = PendingClipboardQueue::new(16);
    let now = connect_clipboard::now_unix();
    assert!(queue.push(item.clone(), now));
    assert!(!queue.push(item, now));
}

#[tokio::test]
async fn unified_dispatcher_handles_both_transfer_and_clipboard() {
    let src_dir = tempfile::tempdir().unwrap();
    let dst_dir = tempfile::tempdir().unwrap();
    let sample = src_dir.path().join("note.txt");
    std::fs::write(&sample, b"from dispatcher").unwrap();
    let (items, sources) = collect_sources(&[sample]).unwrap();

    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());
    let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
    let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
    let addr_a = ep_a.local_addr().unwrap();

    let mut policy = PermissionPolicy::minimal_after_pairing();
    policy.set(Capability::ClipboardReceive, PermissionDecision::Allow);
    let dst = dst_dir.path().to_path_buf();

    let server = tokio::spawn(async move {
        // First connection: ClipboardOffer
        let (c1, _) = ep_a.accept().await.unwrap().unwrap();
        let p1 = receive_incoming(&c1, &dst, &policy, |_| true)
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), c1.closed()).await;

        // Second connection: TransferOffer
        let (c2, _) = ep_a.accept().await.unwrap().unwrap();
        let p2 = receive_incoming(&c2, &dst, &policy, |_| true)
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), c2.closed()).await;

        ep_a.close();
        (p1, p2)
    });

    let (cb_conn, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    let (offer, data) =
        build_text_event(id_b.device_id.clone(), "clip-via-dispatch", 60, false).unwrap();
    clipboard_wire::send_clipboard(&cb_conn, &offer, &data)
        .await
        .unwrap();
    cb_conn.close(0u32.into(), b"done");

    let (tx_conn, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    transfer_wire::send_transfer(&tx_conn, "tx-dispatch-1", &items, &sources)
        .await
        .unwrap();
    tx_conn.close(0u32.into(), b"done");
    ep_b.wait_idle().await;

    let (p1, p2) = server.await.unwrap();
    assert!(matches!(p1, IncomingPayload::Clipboard(item) if item.text == "clip-via-dispatch"));
    assert!(matches!(
        p2,
        IncomingPayload::Transfer { item_count: 1, .. }
    ));
    assert_eq!(
        std::fs::read(dst_dir.path().join("note.txt")).unwrap(),
        b"from dispatcher"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_reject_writes_no_file_and_accept_verifies_bytes() {
    let src_dir = tempfile::tempdir().unwrap();
    let dst_dir = tempfile::tempdir().unwrap();
    let src_file = src_dir.path().join("Café Report.txt");
    let payload = b"consent-gated EasyDrop payload 12345";
    std::fs::write(&src_file, payload).unwrap();
    let (items, sources) = collect_sources(std::slice::from_ref(&src_file)).unwrap();

    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());
    let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
    let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
    let addr_a = ep_a.local_addr().unwrap();

    let mut policy = PermissionPolicy::default();
    policy.set(Capability::TransferReceive, PermissionDecision::Prompt);

    let dst_c = dst_dir.path().to_path_buf();
    let server = tokio::spawn(async move {
        // Offer 1: explicitly rejected -> must write zero files.
        let (conn1, _) = ep_a.accept().await.unwrap().unwrap();
        let rej = receive_incoming(&conn1, &dst_c, &policy, |_offer| false).await;
        assert!(matches!(rej, Err(ConnectError::Cancelled)));

        // Offer 2: explicitly accepted -> must commit verified exact bytes.
        let (conn2, _) = ep_a.accept().await.unwrap().unwrap();
        let acc = receive_incoming(&conn2, &dst_c, &policy, |_offer| true)
            .await
            .unwrap();
        assert!(matches!(
            acc,
            IncomingPayload::Transfer { item_count: 1, .. }
        ));
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn2.closed()).await;
        ep_a.close();
    });

    let (conn_rej, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    let send_rej = transfer_wire::send_transfer(&conn_rej, "tx-rej-1", &items, &sources).await;
    assert!(send_rej.is_err());
    conn_rej.close(0u32.into(), b"done");
    assert!(!dst_dir.path().join("Café Report.txt").exists());

    let (conn_acc, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    transfer_wire::send_transfer(&conn_acc, "tx-acc-1", &items, &sources)
        .await
        .unwrap();
    conn_acc.close(0u32.into(), b"done");
    ep_b.wait_idle().await;

    server.await.unwrap();
    let received = dst_dir.path().join("Café Report.txt");
    assert_eq!(std::fs::read(&received).unwrap(), payload);
    assert_eq!(
        blake3_file(&received).unwrap(),
        blake3_file(&src_file).unwrap()
    );
}

#[tokio::test]
async fn streaming_single_pass_transfer_reports_stage_timings() {
    let src_dir = tempfile::tempdir().unwrap();
    let dst_dir = tempfile::tempdir().unwrap();
    let file_path = src_dir.path().join("video_sample.bin");
    // Span several send windows and finish on a partial block. Corrupt reuse
    // of any in-flight buffer must be caught by the destination hash below.
    let data: Vec<u8> = (0..(6 * 1024 * 1024 + 137))
        .map(|i| (i % 239) as u8)
        .collect();
    std::fs::write(&file_path, &data).unwrap();
    let expected = blake3_file(&file_path).unwrap();
    let (items, sources) = collect_sources(&[file_path]).unwrap();

    let id_a = Arc::new(Identity::generate().unwrap());
    let id_b = Arc::new(Identity::generate().unwrap());
    let ep_a = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_a.clone()).unwrap();
    let ep_b = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), id_b.clone()).unwrap();
    let addr_a = ep_a.local_addr().unwrap();
    let dst = dst_dir.path().to_path_buf();

    let recv_task = tokio::spawn(async move {
        let (conn, fp) = ep_a.accept().await.unwrap().unwrap();
        let res = transfer_wire::receive_transfer(&conn, &fp, &dst, |_| true)
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        ep_a.close();
        res
    });

    let (conn, _) = ep_b.connect(addr_a, Some(&id_a.fingerprint)).await.unwrap();
    let timings = transfer_wire::send_transfer_timed(&conn, "tx-timed-1", &items, &sources)
        .await
        .unwrap();
    conn.close(0u32.into(), b"done");
    ep_b.wait_idle().await;
    let _ = recv_task.await.unwrap();

    assert_eq!(timings.bytes_sent, data.len() as u64);
    assert_eq!(timings.resumed_bytes, 0);
    assert!(timings.first_byte_ms.is_some());
    assert!(timings.total_ms >= timings.offer_ms);
    assert_eq!(
        blake3_file(&dst_dir.path().join("video_sample.bin")).unwrap(),
        expected
    );
    assert!(
        !dst_dir
            .path()
            .join(".easyconnect-staging-tx-timed-1")
            .exists(),
        "empty staging directory must be cleaned up after finalization"
    );
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[tokio::test]
async fn failed_route_falls_back_before_offering_and_missing_folder_is_recreated() {
    let a = Arc::new(Identity::generate().unwrap());
    let b = Arc::new(Identity::generate().unwrap());
    let receiver = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), a.clone()).unwrap();
    let sender = TransportEndpoint::bind("127.0.0.1:0".parse().unwrap(), b).unwrap();
    let good = receiver.local_addr().unwrap();
    let blackhole = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let stale = blackhole.local_addr().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("missing");
    let file = dir.path().join("test.bin");
    std::fs::write(&file, b"only once").unwrap();
    let (items, sources) = collect_sources(&[file]).unwrap();
    let task = tokio::spawn(async move {
        let (conn, fp) = receiver.accept().await.unwrap().unwrap();
        transfer_wire::receive_transfer(&conn, &fp, &root, |_| true).await.unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
    });
    let conn = sender.connect_preferred(vec![stale, stale, good], &a.fingerprint).await.unwrap();
    assert_eq!(conn.remote_address(), good);
    transfer_wire::send_transfer(&conn, "fallback", &items, &sources).await.unwrap();
    conn.close(0u32.into(), b"done");
    task.await.unwrap();
    assert_eq!(std::fs::read(dir.path().join("missing/test.bin")).unwrap(), b"only once");
    assert_eq!(std::fs::read_dir(dir.path().join("missing")).unwrap().count(), 1);
}
