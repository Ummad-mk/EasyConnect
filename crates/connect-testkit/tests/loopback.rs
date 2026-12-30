//! End-to-end loopback security & EasyDrop transfer tests over real QUIC / mTLS 1.3.

use std::sync::Arc;

use connect_core::{ConnectError, DeviceOs};
use connect_identity::{Identity, InviteRegistry, PairingInvite};
use connect_storage::Store;
use connect_transfer::{blake3_file, collect_sources, staging_path_for};
use connect_transport::{TransportEndpoint, pairing, transfer_wire};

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

        // Attempting a replay of the same invite must fail.
        let replay = reg.verify_and_consume(&invite.invite_id, &invite.nonce);
        assert!(matches!(replay, Err(ConnectError::InviteReplayed)));
        // Wait for the client to receive PairConfirm and close gracefully.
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

    // Pre-populate a partial `.ecpart` staging file to verify offset resume works.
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
        // Wait for the sender to receive TransferOutcome and close gracefully.
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
        ep_recv.close();
        res
    });

    let (conn, _) = ep_send
        .connect(recv_addr, Some(&id_recv.fingerprint))
        .await
        .unwrap();
    transfer_wire::send_transfer(&conn, tx_id, &items, &sources)
        .await
        .unwrap();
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
