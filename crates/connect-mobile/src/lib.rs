//! Thin JNI bridge exposing EasyConnect's shared Rust engine to the Android companion app.
//!
//! Kotlin owns Android lifecycle, permissions, `WifiManager.MulticastLock`, Storage Access
//! Framework (SAF), and foreground notifications; Rust owns cryptographic identity,
//! pairing, mutual TLS 1.3 QUIC transport, EasyDrop verification, and SQLite state.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use connect_clipboard::{DEFAULT_CLIPBOARD_TTL_SECS, build_text_event};
use connect_core::{DeviceId, Visibility, normalize_device_name};
use connect_identity::{Identity, PairingInvite, default_keystore};
#[cfg(unix)]
use connect_protocol::TransferItem;
use connect_storage::{Store, TransferHistoryRecord};
use connect_transfer::collect_sources;
use connect_transport::discovery::DiscoveryService;
use connect_transport::{
    IncomingPayload, SessionCoordinator, TransportEndpoint, clipboard_wire, pairing,
    receive_incoming, transfer_wire,
};
use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use serde::Serialize;

struct ListenerHandle {
    stop: Arc<tokio::sync::Notify>,
}

static LISTENER: OnceLock<Mutex<Option<ListenerHandle>>> = OnceLock::new();

fn listener_slot() -> &'static Mutex<Option<ListenerHandle>> {
    LISTENER.get_or_init(|| Mutex::new(None))
}

#[derive(Serialize)]
struct StatusDto {
    ok: bool,
    device_id: String,
    device_name: String,
    fingerprint: String,
    trusted_count: usize,
    error: Option<String>,
}

#[derive(Serialize)]
struct PeerDto {
    device_id: String,
    name: String,
    os: String,
    trusted: bool,
    last_addr: Option<String>,
    last_seen_unix: Option<i64>,
}

#[derive(Serialize)]
struct ResultDto {
    ok: bool,
    message: String,
    code: Option<String>,
    total_ms: Option<u128>,
    first_byte_ms: Option<u128>,
    last_byte_ms: Option<u128>,
    bytes_sent: Option<u64>,
    mb_per_sec: Option<f64>,
}

fn ok_result(message: impl Into<String>) -> ResultDto {
    ResultDto {
        ok: true,
        message: message.into(),
        code: None,
        total_ms: None,
        first_byte_ms: None,
        last_byte_ms: None,
        bytes_sent: None,
        mb_per_sec: None,
    }
}

fn err_result(err: impl std::fmt::Display) -> ResultDto {
    ResultDto {
        ok: false,
        message: err.to_string(),
        code: None,
        total_ms: None,
        first_byte_ms: None,
        last_byte_ms: None,
        bytes_sent: None,
        mb_per_sec: None,
    }
}

fn read_jstring(env: &mut JNIEnv<'_>, s: JString<'_>) -> Result<String, String> {
    env.get_string(&s)
        .map(|js| js.into())
        .map_err(|e| format!("invalid JNI string: {e}"))
}

fn return_json<T: Serialize>(env: &mut JNIEnv<'_>, val: &T) -> jstring {
    let json = serde_json::to_string(val)
        .unwrap_or_else(|e| format!(r#"{{"ok":false,"message":"serialize error: {e}"}}"#));
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn load_state(state_dir: &str) -> Result<(Identity, Store, String), String> {
    let dir = PathBuf::from(state_dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ks = default_keystore();
    let identity = Identity::load_or_create(&dir, ks.as_ref()).map_err(|e| e.to_string())?;
    let store = Store::open(&dir.join("easyconnect.db")).map_err(|e| e.to_string())?;
    let name = store
        .get_setting("device_name")
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| "EasyConnect Android".to_string());
    Ok((identity, store, name))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn build_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime: {e}"))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeInit(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    device_name: JString<'_>,
) -> jstring {
    let res = (|| -> Result<StatusDto, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let raw_name = read_jstring(&mut env, device_name)?;
        let (identity, store, _) = load_state(&dir)?;
        let clean_name = normalize_device_name(&raw_name);
        store
            .set_setting("device_name", &clean_name)
            .map_err(|e| e.to_string())?;
        let trusted_count = store
            .list_trusted_peers()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|p| !p.revoked)
            .count();
        Ok(StatusDto {
            ok: true,
            device_id: identity.device_id.to_string(),
            device_name: clean_name,
            fingerprint: identity.fingerprint.to_string(),
            trusted_count,
            error: None,
        })
    })();

    let dto = res.unwrap_or_else(|e| StatusDto {
        ok: false,
        device_id: String::new(),
        device_name: String::new(),
        fingerprint: String::new(),
        trusted_count: 0,
        error: Some(e),
    });
    return_json(&mut env, &dto)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeListPeers(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
) -> jstring {
    let peers: Vec<PeerDto> = read_jstring(&mut env, state_dir)
        .ok()
        .and_then(|dir| load_state(&dir).ok())
        .and_then(|(_, store, _)| store.list_trusted_peers().ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.revoked)
        .map(|p| PeerDto {
            device_id: p.device_id.to_string(),
            name: p.name,
            os: format!("{:?}", p.os).to_lowercase(),
            trusted: true,
            last_addr: p.last_addr,
            last_seen_unix: p.last_seen_unix,
        })
        .collect();
    return_json(&mut env, &peers)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativePairJoin(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    qr_json: JString<'_>,
) -> jstring {
    let res = (|| -> Result<ResultDto, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let qr = read_jstring(&mut env, qr_json)?;
        let invite = PairingInvite::from_qr_json(&qr).map_err(|e| e.to_string())?;
        let (identity, store, name) = load_state(&dir)?;
        let identity = Arc::new(identity);
        let rt = build_runtime()?;
        let paired = rt
            .block_on(async move {
                let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
                let ep = TransportEndpoint::bind(bind, identity.clone())?;
                let (conn, peer_fp) = ep
                    .connect(invite.endpoint, Some(&invite.fingerprint))
                    .await?;
                let paired = pairing::pair_as_initiator(
                    &conn,
                    &identity.fingerprint,
                    &name,
                    &invite,
                    &peer_fp,
                    |_code, _peer_name| true,
                )
                .await?;
                conn.close(0u32.into(), b"done");
                ep.wait_idle().await;
                Ok::<_, connect_core::ConnectError>((paired, invite.endpoint))
            })
            .map_err(|e| e.to_string())?;
        let (peer, endpoint) = paired;
        let peer_id = peer.fingerprint.device_id();
        store
            .add_trusted_peer(&peer_id, &peer.name, peer.os, &peer.fingerprint)
            .map_err(|e| e.to_string())?;
        let _ = store.update_peer_endpoint(&peer_id, &endpoint.to_string());
        Ok(ResultDto {
            ok: true,
            message: format!("Paired with {} ({})", peer.name, peer_id),
            code: Some(peer.verification_code),
            total_ms: None,
            first_byte_ms: None,
            last_byte_ms: None,
            bytes_sent: None,
            mb_per_sec: None,
        })
    })();
    let dto = res.unwrap_or_else(err_result);
    return_json(&mut env, &dto)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeSendFile(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    target_addr: JString<'_>,
    peer_id: JString<'_>,
    file_path: JString<'_>,
) -> jstring {
    let res = (|| -> Result<ResultDto, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let addr_s = read_jstring(&mut env, target_addr)?;
        let peer_s = read_jstring(&mut env, peer_id)?;
        let path_s = read_jstring(&mut env, file_path)?;
        let addr: SocketAddr = addr_s.parse().map_err(|e| format!("invalid addr: {e}"))?;
        let dev_id = DeviceId::parse(&peer_s).map_err(|e| e.to_string())?;
        let (identity, store, _) = load_state(&dir)?;
        let peer = store
            .get_peer(&dev_id)
            .map_err(|e| e.to_string())?
            .filter(|p| !p.revoked)
            .ok_or_else(|| "peer not trusted or revoked".to_string())?;
        let (items, sources) =
            collect_sources(&[PathBuf::from(&path_s)]).map_err(|e| e.to_string())?;
        let tx_id = format!("and-tx-{}", now_unix());
        let rt = build_runtime()?;
        let timings = rt
            .block_on(async move {
                let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
                let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
                let (conn, _) = ep.connect(addr, Some(&peer.fingerprint)).await?;
                let t = transfer_wire::send_transfer_timed(&conn, &tx_id, &items, &sources).await?;
                conn.close(0u32.into(), b"done");
                ep.wait_idle().await;
                Ok::<_, connect_core::ConnectError>((t, tx_id))
            })
            .map_err(|e| e.to_string())?;
        let (t, id) = timings;
        let _ = store.update_peer_endpoint(&dev_id, &addr.to_string());
        let _ = store.record_transfer(&TransferHistoryRecord {
            transfer_id: id.clone(),
            peer_id: dev_id.to_string(),
            direction: "send".into(),
            total_bytes: t.bytes_sent,
            item_count: 1,
            status: "ok".into(),
            error: None,
            completed_at_unix: now_unix(),
        });
        let mb_per_sec = if t.total_ms > 0 {
            Some((t.bytes_sent as f64 / 1_000_000.0) / (t.total_ms as f64 / 1000.0))
        } else {
            None
        };
        Ok(ResultDto {
            ok: true,
            message: format!(
                "{:.2} MB in {} ms ({:.1} MB/s)",
                t.bytes_sent as f64 / 1_000_000.0,
                t.total_ms,
                mb_per_sec.unwrap_or(0.0)
            ),
            code: None,
            total_ms: Some(t.total_ms),
            first_byte_ms: t.first_byte_ms,
            last_byte_ms: Some(t.last_byte_ms),
            bytes_sent: Some(t.bytes_sent),
            mb_per_sec,
        })
    })();
    let dto = res.unwrap_or_else(err_result);
    return_json(&mut env, &dto)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeSendFd(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    target_addr: JString<'_>,
    peer_id: JString<'_>,
    fd: jint,
    display_name: JString<'_>,
    file_size: jni::sys::jlong,
) -> jstring {
    #[cfg(unix)]
    let res = (|| -> Result<ResultDto, String> {
        use std::os::unix::io::FromRawFd;

        // SAFETY: Kotlin passes a detached `ParcelFileDescriptor.detachFd()` owned exclusively here.
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        let dir = read_jstring(&mut env, state_dir)?;
        let addr_s = read_jstring(&mut env, target_addr)?;
        let peer_s = read_jstring(&mut env, peer_id)?;
        let raw_name = read_jstring(&mut env, display_name)?;
        let addr: SocketAddr = addr_s.parse().map_err(|e| format!("invalid addr: {e}"))?;
        let dev_id = DeviceId::parse(&peer_s).map_err(|e| e.to_string())?;
        let size = u64::try_from(file_size).map_err(|_| "negative file size".to_string())?;
        let safe_name = connect_transfer::validate_relative_path(&raw_name)
            .unwrap_or_else(|_| "shared_file".to_string());
        let (identity, store, _) = load_state(&dir)?;
        let peer = store
            .get_peer(&dev_id)
            .map_err(|e| e.to_string())?
            .filter(|p| !p.revoked)
            .ok_or_else(|| "peer not trusted or revoked".to_string())?;

        let items = vec![TransferItem {
            path: safe_name,
            size,
            dir: false,
            mtime_ms: None,
        }];
        let sources = vec![Some(transfer_wire::TransferSource::OpenFile(file))];
        let tx_id = format!("and-tx-{}", now_unix());
        let rt = build_runtime()?;
        let timings = rt
            .block_on(async move {
                let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
                let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
                let (conn, _) = ep.connect(addr, Some(&peer.fingerprint)).await?;
                let t = transfer_wire::send_sources_timed(&conn, &tx_id, &items, sources).await?;
                conn.close(0u32.into(), b"done");
                ep.wait_idle().await;
                Ok::<_, connect_core::ConnectError>((t, tx_id))
            })
            .map_err(|e| e.to_string())?;
        let (t, id) = timings;
        let _ = store.update_peer_endpoint(&dev_id, &addr.to_string());
        let _ = store.record_transfer(&TransferHistoryRecord {
            transfer_id: id,
            peer_id: dev_id.to_string(),
            direction: "send".into(),
            total_bytes: t.bytes_sent,
            item_count: 1,
            status: "ok".into(),
            error: None,
            completed_at_unix: now_unix(),
        });
        let mb_per_sec = if t.total_ms > 0 {
            Some((t.bytes_sent as f64 / 1_000_000.0) / (t.total_ms as f64 / 1000.0))
        } else {
            None
        };
        Ok(ResultDto {
            ok: true,
            message: format!(
                "{:.2} MB in {} ms ({:.1} MB/s)",
                t.bytes_sent as f64 / 1_000_000.0,
                t.total_ms,
                mb_per_sec.unwrap_or(0.0)
            ),
            code: None,
            total_ms: Some(t.total_ms),
            first_byte_ms: t.first_byte_ms,
            last_byte_ms: Some(t.last_byte_ms),
            bytes_sent: Some(t.bytes_sent),
            mb_per_sec,
        })
    })();
    #[cfg(not(unix))]
    let res: Result<ResultDto, String> = {
        let _ = (state_dir, target_addr, peer_id, fd, display_name, file_size);
        Err("nativeSendFd is only supported on Android/Unix".into())
    };
    let dto = res.unwrap_or_else(err_result);
    return_json(&mut env, &dto)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeSendClipboard(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    target_addr: JString<'_>,
    peer_id: JString<'_>,
    text: JString<'_>,
) -> jstring {
    let res = (|| -> Result<ResultDto, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let addr_s = read_jstring(&mut env, target_addr)?;
        let peer_s = read_jstring(&mut env, peer_id)?;
        let text_s = read_jstring(&mut env, text)?;
        let addr: SocketAddr = addr_s.parse().map_err(|e| format!("invalid addr: {e}"))?;
        let dev_id = DeviceId::parse(&peer_s).map_err(|e| e.to_string())?;
        let (identity, store, _) = load_state(&dir)?;
        let peer = store
            .get_peer(&dev_id)
            .map_err(|e| e.to_string())?
            .filter(|p| !p.revoked)
            .ok_or_else(|| "peer not trusted or revoked".to_string())?;
        let (offer, data) = build_text_event(
            identity.device_id.clone(),
            &text_s,
            DEFAULT_CLIPBOARD_TTL_SECS,
            false,
        )
        .map_err(|e| e.to_string())?;
        let rt = build_runtime()?;
        rt.block_on(async move {
            let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
            let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
            let (conn, _) = ep.connect(addr, Some(&peer.fingerprint)).await?;
            let r = clipboard_wire::send_clipboard(&conn, &offer, &data).await;
            conn.close(0u32.into(), b"done");
            ep.wait_idle().await;
            r
        })
        .map_err(|e| e.to_string())?;
        Ok(ok_result("Clipboard text sent"))
    })();
    let dto = res.unwrap_or_else(err_result);
    return_json(&mut env, &dto)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeRevokePeer(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    device_id: JString<'_>,
) -> jboolean {
    let ok = (|| -> Result<bool, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let dev_s = read_jstring(&mut env, device_id)?;
        let dev_id = DeviceId::parse(&dev_s).map_err(|e| e.to_string())?;
        let (_, store, _) = load_state(&dir)?;
        store.revoke_peer(&dev_id).map_err(|e| e.to_string())
    })()
    .unwrap_or(false);
    u8::from(ok)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeStartListener(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    inbox_dir: JString<'_>,
    requested_port: jint,
) -> jint {
    let Ok(dir) = read_jstring(&mut env, state_dir) else {
        return -1;
    };
    let Ok(inbox_s) = read_jstring(&mut env, inbox_dir) else {
        return -1;
    };
    let Ok((identity, store, _)) = load_state(&dir) else {
        return -1;
    };
    let port = requested_port.clamp(0, 65535) as u16;
    let bind: SocketAddr = format!("0.0.0.0:{port}").parse().unwrap();

    // Stop any previous listener cleanly before binding anew.
    if let Ok(mut guard) = listener_slot().lock()
        && let Some(prev) = guard.take()
    {
        prev.stop.notify_waiters();
    }

    let (port_tx, port_rx) = std::sync::mpsc::channel::<i32>();
    let stop = Arc::new(tokio::sync::Notify::new());
    let stop_c = stop.clone();

    let spawned = std::thread::Builder::new()
        .name("easyconnect-android-net".into())
        .spawn(move || {
            let Ok(rt) = build_runtime() else {
                let _ = port_tx.send(-1);
                return;
            };
            rt.block_on(async move {
                let identity = Arc::new(identity);
                let Ok(ep) = TransportEndpoint::bind(bind, identity.clone()) else {
                    let _ = port_tx.send(-1);
                    return;
                };
                let Ok(local) = ep.local_addr() else {
                    let _ = port_tx.send(-1);
                    return;
                };
                let actual_port = local.port();
                let mut mdns = DiscoveryService::start().ok().map(|(mut svc, _rx)| {
                    let id_str = identity.device_id.to_string();
                    let hint = &id_str[..id_str.len().min(12)];
                    let _ = svc.advertise(hint, actual_port, Visibility::Trusted);
                    svc
                });
                let _ = port_tx.send(actual_port as i32);

                let store = Arc::new(Mutex::new(store));
                let sessions = Arc::new(SessionCoordinator::new());
                let inbox = PathBuf::from(inbox_s);

                loop {
                    tokio::select! {
                        _ = stop_c.notified() => break,
                        incoming = ep.accept() => {
                            let Some(Ok((conn, peer_fp))) = incoming else { continue };
                            let peer_id = peer_fp.device_id();
                            let policy = {
                                let Ok(db) = store.lock() else { continue };
                                if !db.is_trusted_fingerprint(&peer_fp).unwrap_or(false) {
                                    conn.close(2u32.into(), b"untrusted peer");
                                    continue;
                                }
                                let _ = db.update_peer_endpoint(&peer_id, &conn.remote_address().to_string());
                                db.get_policy(&peer_id).unwrap_or_default()
                            };
                            sessions.register(peer_id.clone(), conn.clone());
                            let inbox_c = inbox.clone();
                            let store_c = store.clone();
                            let sessions_c = sessions.clone();
                            tokio::spawn(async move {
                                let res = receive_incoming(&conn, &inbox_c, &policy, |_offer| true).await;
                                if let Ok(IncomingPayload::Transfer {
                                    transfer_id,
                                    total_bytes,
                                    item_count,
                                }) = res
                                    && let Ok(db) = store_c.lock()
                                {
                                    let _ = db.record_transfer(&TransferHistoryRecord {
                                        transfer_id,
                                        peer_id: peer_id.to_string(),
                                        direction: "receive".into(),
                                        total_bytes,
                                        item_count: item_count as u32,
                                        status: "ok".into(),
                                        error: None,
                                        completed_at_unix: now_unix(),
                                    });
                                }
                                let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
                                sessions_c.unregister(&peer_id, &conn);
                            });
                        }
                    }
                }
                sessions.close_all(b"stopped");
                if let Some(svc) = mdns.take() {
                    svc.shutdown();
                }
                ep.close();
            });
        });

    if spawned.is_err() {
        return -1;
    }
    let bound_port = port_rx.recv_timeout(Duration::from_secs(5)).unwrap_or(-1);
    if bound_port > 0
        && let Ok(mut guard) = listener_slot().lock()
    {
        *guard = Some(ListenerHandle { stop });
    }
    bound_port
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeStopListener(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    if let Ok(mut guard) = listener_slot().lock()
        && let Some(prev) = guard.take()
    {
        prev.stop.notify_waiters();
    }
}
