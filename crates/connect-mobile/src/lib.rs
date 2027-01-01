//! Thin JNI bridge exposing EasyConnect's shared Rust engine to the Android companion app.
//!
//! Kotlin owns Android lifecycle, permissions, `WifiManager.MulticastLock`, Storage Access
//! Framework (SAF), and foreground notifications; Rust owns cryptographic identity,
//! pairing, mutual TLS 1.3 QUIC transport, EasyDrop verification, and SQLite state.
//!
//! Step 1 (3-4x speed plan):
//! - Reuses a single lifecycle-owned Tokio runtime across calls (no per-send thread pool spawn).
//! - Batches multiple selected/shared URIs (`nativeSendFds`) into ONE manifest, ONE offer,
//!   and ONE QUIC connection with zero-copy detached SAF file descriptors.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use connect_clipboard::{DEFAULT_CLIPBOARD_TTL_SECS, build_text_event};
use connect_core::{
    Capability, DeviceId, PermissionDecision, Visibility, normalize_device_name,
};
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
use jni::objects::{JClass, JIntArray, JLongArray, JObjectArray, JString};
use jni::sys::{jboolean, jint, jstring};
use serde::Serialize;

struct ListenerHandle {
    stop: Arc<tokio::sync::Notify>,
}

struct PendingConfirm {
    peer_name: String,
    code: String,
    tx: std::sync::mpsc::Sender<bool>,
}

struct PendingOfferUi {
    transfer_id: String,
    peer_name: String,
    item_count: usize,
    total_bytes: u64,
    tx: std::sync::mpsc::Sender<bool>,
}

static LISTENER: OnceLock<Mutex<Option<ListenerHandle>>> = OnceLock::new();
static SHARED_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static PENDING_PAIR: OnceLock<Mutex<Option<PendingConfirm>>> = OnceLock::new();
static PENDING_OFFER: OnceLock<Mutex<Option<PendingOfferUi>>> = OnceLock::new();

fn pending_pair_slot() -> &'static Mutex<Option<PendingConfirm>> {
    PENDING_PAIR.get_or_init(|| Mutex::new(None))
}

fn pending_offer_slot() -> &'static Mutex<Option<PendingOfferUi>> {
    PENDING_OFFER.get_or_init(|| Mutex::new(None))
}

fn listener_slot() -> &'static Mutex<Option<ListenerHandle>> {
    LISTENER.get_or_init(|| Mutex::new(None))
}

/// Reuse a single shared Tokio runtime across all JNI calls (eliminates thread-pool spin-up cost).
fn shared_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    if let Some(rt) = SHARED_RT.get() {
        return Ok(rt);
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime: {e}"))?;
    let _ = SHARED_RT.set(rt);
    Ok(SHARED_RT.get().expect("runtime initialized"))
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
    item_count: Option<usize>,
    connect_ms: Option<u128>,
    offer_ms: Option<u128>,
    first_byte_ms: Option<u128>,
    last_byte_ms: Option<u128>,
    total_ms: Option<u128>,
    bytes_sent: Option<u64>,
    mb_per_sec: Option<f64>,
}

fn ok_result(message: impl Into<String>) -> ResultDto {
    ResultDto {
        ok: true,
        message: message.into(),
        code: None,
        item_count: None,
        connect_ms: None,
        offer_ms: None,
        first_byte_ms: None,
        last_byte_ms: None,
        total_ms: None,
        bytes_sent: None,
        mb_per_sec: None,
    }
}

fn err_result(err: impl std::fmt::Display) -> ResultDto {
    ResultDto {
        ok: false,
        message: err.to_string(),
        code: None,
        item_count: None,
        connect_ms: None,
        offer_ms: None,
        first_byte_ms: None,
        last_byte_ms: None,
        total_ms: None,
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
        // Warm up the shared runtime in the background during init.
        let _ = shared_runtime();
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
        let rt = shared_runtime()?;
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
                    |code, peer_name| {
                        let (tx, rx) = std::sync::mpsc::channel::<bool>();
                        if let Ok(mut slot) = pending_pair_slot().lock() {
                            *slot = Some(PendingConfirm {
                                peer_name: peer_name.to_string(),
                                code: code.to_string(),
                                tx,
                            });
                        } else {
                            return false;
                        }
                        let decision = rx.recv_timeout(Duration::from_secs(60)).unwrap_or(false);
                        if let Ok(mut slot) = pending_pair_slot().lock() {
                            *slot = None;
                        }
                        decision
                    },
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
            item_count: None,
            connect_ms: None,
            offer_ms: None,
            first_byte_ms: None,
            last_byte_ms: None,
            total_ms: None,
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
        let rt = shared_runtime()?;
        let wall_start = Instant::now();
        let (t, connect_ms) = rt
            .block_on(async move {
                let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
                let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
                let c_start = Instant::now();
                let (conn, _) = ep.connect(addr, Some(&peer.fingerprint)).await?;
                let connect_ms = c_start.elapsed().as_millis();
                let t = transfer_wire::send_transfer_timed(&conn, &tx_id, &items, &sources).await?;
                conn.close(0u32.into(), b"done");
                // Move endpoint idle drain off the user-visible completion path.
                tokio::spawn(async move { ep.wait_idle().await });
                Ok::<_, connect_core::ConnectError>((t, connect_ms))
            })
            .map_err(|e| e.to_string())?;
        let total_ms = wall_start.elapsed().as_millis();
        let _ = store.update_peer_endpoint(&dev_id, &addr.to_string());
        let _ = store.record_transfer(&TransferHistoryRecord {
            transfer_id: format!("and-tx-{}", now_unix()),
            peer_id: dev_id.to_string(),
            direction: "send".into(),
            total_bytes: t.bytes_sent,
            item_count: 1,
            status: "ok".into(),
            error: None,
            completed_at_unix: now_unix(),
        });
        let mb_per_sec = if total_ms > 0 {
            Some((t.bytes_sent as f64 / 1_000_000.0) / (total_ms as f64 / 1000.0))
        } else {
            None
        };
        Ok(ResultDto {
            ok: true,
            message: format!(
                "{:.2} MB in {} ms ({:.1} MB/s)",
                t.bytes_sent as f64 / 1_000_000.0,
                total_ms,
                mb_per_sec.unwrap_or(0.0)
            ),
            code: None,
            item_count: Some(1),
            connect_ms: Some(connect_ms),
            offer_ms: Some(t.offer_ms),
            first_byte_ms: t.first_byte_ms,
            last_byte_ms: Some(t.last_byte_ms),
            total_ms: Some(total_ms),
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
        let dir = read_jstring(&mut env, state_dir)?;
        let addr_s = read_jstring(&mut env, target_addr)?;
        let peer_s = read_jstring(&mut env, peer_id)?;
        let name = read_jstring(&mut env, display_name)?;
        send_fd_batch(&dir, &addr_s, &peer_s, &[(fd, name, file_size)])
    })();
    #[cfg(not(unix))]
    let res: Result<ResultDto, String> = {
        let _ = (state_dir, target_addr, peer_id, fd, display_name, file_size);
        Err("nativeSendFd is only supported on Android/Unix".into())
    };
    let dto = res.unwrap_or_else(err_result);
    return_json(&mut env, &dto)
}

/// Zero-copy batched send: passes multiple detached SAF file descriptors into ONE manifest,
/// ONE offer, and ONE authenticated QUIC connection using the shared runtime.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeSendFds(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    target_addr: JString<'_>,
    peer_id: JString<'_>,
    fds: JIntArray<'_>,
    display_names: JObjectArray<'_>,
    file_sizes: JLongArray<'_>,
) -> jstring {
    #[cfg(unix)]
    let res = (|| -> Result<ResultDto, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let addr_s = read_jstring(&mut env, target_addr)?;
        let peer_s = read_jstring(&mut env, peer_id)?;
        let count = env.get_array_length(&fds).map_err(|e| e.to_string())? as usize;
        if count == 0 {
            return Err("empty batch".into());
        }
        let mut fd_vec = vec![0i32; count];
        env.get_int_array_region(&fds, 0, &mut fd_vec)
            .map_err(|e| e.to_string())?;
        let mut size_vec = vec![0i64; count];
        env.get_long_array_region(&file_sizes, 0, &mut size_vec)
            .map_err(|e| e.to_string())?;

        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let obj = env
                .get_object_array_element(&display_names, i as i32)
                .map_err(|e| e.to_string())?;
            let jname: JString<'_> = obj.into();
            let name = read_jstring(&mut env, jname)?;
            entries.push((fd_vec[i], name, size_vec[i]));
        }
        send_fd_batch(&dir, &addr_s, &peer_s, &entries)
    })();
    #[cfg(not(unix))]
    let res: Result<ResultDto, String> = {
        let _ = (
            state_dir,
            target_addr,
            peer_id,
            fds,
            display_names,
            file_sizes,
        );
        Err("nativeSendFds is only supported on Android/Unix".into())
    };
    let dto = res.unwrap_or_else(err_result);
    return_json(&mut env, &dto)
}

#[cfg(unix)]
fn send_fd_batch(
    state_dir: &str,
    addr_s: &str,
    peer_s: &str,
    entries: &[(i32, String, i64)],
) -> Result<ResultDto, String> {
    use std::collections::HashSet;
    use std::os::unix::io::FromRawFd;

    let mut items = Vec::with_capacity(entries.len());
    let mut sources = Vec::with_capacity(entries.len());
    let mut used_names = HashSet::new();

    for (fd, raw_name, file_size) in entries {
        // SAFETY: Kotlin passes detached FDs owned exclusively by this call.
        let file = unsafe { std::fs::File::from_raw_fd(*fd) };
        let size = u64::try_from(*file_size).map_err(|_| "negative file size".to_string())?;
        let base = connect_transfer::validate_relative_path(raw_name)
            .unwrap_or_else(|_| "shared_file".to_string());
        let mut unique = base.clone();
        let mut n = 2usize;
        while !used_names.insert(unique.to_lowercase()) {
            unique = match base.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
                _ => format!("{base} ({n})"),
            };
            n += 1;
        }
        items.push(TransferItem {
            path: unique,
            size,
            dir: false,
            mtime_ms: None,
        });
        sources.push(Some(transfer_wire::TransferSource::OpenFile(file)));
    }

    let addr: SocketAddr = addr_s.parse().map_err(|e| format!("invalid addr: {e}"))?;
    let dev_id = DeviceId::parse(peer_s).map_err(|e| e.to_string())?;
    let (identity, store, _) = load_state(state_dir)?;
    let peer = store
        .get_peer(&dev_id)
        .map_err(|e| e.to_string())?
        .filter(|p| !p.revoked)
        .ok_or_else(|| "peer not trusted or revoked".to_string())?;

    let tx_id = format!("and-tx-{}", now_unix());
    let item_count = items.len();
    let rt = shared_runtime()?;
    let wall_start = Instant::now();
    let (t, connect_ms, id) = rt
        .block_on(async move {
            let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
            let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
            let c_start = Instant::now();
            let (conn, _) = ep.connect(addr, Some(&peer.fingerprint)).await?;
            let connect_ms = c_start.elapsed().as_millis();
            let t = transfer_wire::send_sources_timed(&conn, &tx_id, &items, sources).await?;
            conn.close(0u32.into(), b"done");
            tokio::spawn(async move { ep.wait_idle().await });
            Ok::<_, connect_core::ConnectError>((t, connect_ms, tx_id))
        })
        .map_err(|e| e.to_string())?;
    let total_ms = wall_start.elapsed().as_millis();

    let _ = store.update_peer_endpoint(&dev_id, &addr.to_string());
    let _ = store.record_transfer(&TransferHistoryRecord {
        transfer_id: id,
        peer_id: dev_id.to_string(),
        direction: "send".into(),
        total_bytes: t.bytes_sent,
        item_count: item_count as u32,
        status: "ok".into(),
        error: None,
        completed_at_unix: now_unix(),
    });
    let mb_per_sec = if total_ms > 0 {
        Some((t.bytes_sent as f64 / 1_000_000.0) / (total_ms as f64 / 1000.0))
    } else {
        None
    };
    Ok(ResultDto {
        ok: true,
        message: format!(
            "{} file(s) · {:.2} MB in {} ms ({:.1} MB/s)",
            item_count,
            t.bytes_sent as f64 / 1_000_000.0,
            total_ms,
            mb_per_sec.unwrap_or(0.0)
        ),
        code: None,
        item_count: Some(item_count),
        connect_ms: Some(connect_ms),
        offer_ms: Some(t.offer_ms),
        first_byte_ms: t.first_byte_ms,
        last_byte_ms: Some(t.last_byte_ms),
        total_ms: Some(total_ms),
        bytes_sent: Some(t.bytes_sent),
        mb_per_sec,
    })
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
        let rt = shared_runtime()?;
        rt.block_on(async move {
            let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
            let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
            let (conn, _) = ep.connect(addr, Some(&peer.fingerprint)).await?;
            let r = clipboard_wire::send_clipboard(&conn, &offer, &data).await;
            conn.close(0u32.into(), b"done");
            tokio::spawn(async move { ep.wait_idle().await });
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

    if let Ok(mut guard) = listener_slot().lock()
        && let Some(prev) = guard.take()
    {
        prev.stop.notify_waiters();
    }

    let Ok(rt) = shared_runtime() else {
        return -1;
    };
    let (port_tx, port_rx) = std::sync::mpsc::channel::<i32>();
    let stop = Arc::new(tokio::sync::Notify::new());
    let stop_c = stop.clone();

    rt.spawn(async move {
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
                        let peer_name = store_c
                            .lock()
                            .ok()
                            .and_then(|db| db.get_peer(&peer_id).ok().flatten())
                            .map(|p| p.name)
                            .unwrap_or_else(|| peer_id.to_string());
                        let res = receive_incoming(&conn, &inbox_c, &policy, |offer| {
                            if policy.decision(Capability::TransferReceive)
                                == PermissionDecision::Allow
                            {
                                return true;
                            }
                            let (tx, rx) = std::sync::mpsc::channel::<bool>();
                            if let Ok(mut slot) = pending_offer_slot().lock() {
                                *slot = Some(PendingOfferUi {
                                    transfer_id: offer.transfer_id.clone(),
                                    peer_name: peer_name.clone(),
                                    item_count: offer.items.len(),
                                    total_bytes: offer.total_bytes,
                                    tx,
                                });
                            } else {
                                return false;
                            }
                            let approved = tokio::task::block_in_place(|| {
                                rx.recv_timeout(Duration::from_secs(60)).unwrap_or(false)
                            });
                            if let Ok(mut slot) = pending_offer_slot().lock() {
                                *slot = None;
                            }
                            approved
                        })
                        .await;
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

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativePendingPair(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    #[derive(Serialize)]
    struct PairPromptDto {
        peer_name: String,
        code: String,
    }
    let dto = pending_pair_slot()
        .lock()
        .ok()
        .and_then(|g| {
            g.as_ref().map(|p| PairPromptDto {
                peer_name: p.peer_name.clone(),
                code: p.code.clone(),
            })
        });
    match dto {
        Some(d) => return_json(&mut env, &d),
        None => env
            .new_string("")
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut()),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeConfirmPair(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    accept: jboolean,
) -> jboolean {
    let ok = if let Ok(mut guard) = pending_pair_slot().lock()
        && let Some(pending) = guard.take()
    {
        pending.tx.send(accept != 0).is_ok()
    } else {
        false
    };
    u8::from(ok)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativePendingOffer(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jstring {
    #[derive(Serialize)]
    struct OfferPromptDto {
        transfer_id: String,
        peer_name: String,
        item_count: usize,
        total_bytes: u64,
    }
    let dto = pending_offer_slot().lock().ok().and_then(|g| {
        g.as_ref().map(|o| OfferPromptDto {
            transfer_id: o.transfer_id.clone(),
            peer_name: o.peer_name.clone(),
            item_count: o.item_count,
            total_bytes: o.total_bytes,
        })
    });
    match dto {
        Some(d) => return_json(&mut env, &d),
        None => env
            .new_string("")
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut()),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeDecideOffer(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    accept: jboolean,
) -> jboolean {
    let ok = if let Ok(mut guard) = pending_offer_slot().lock()
        && let Some(pending) = guard.take()
    {
        pending.tx.send(accept != 0).is_ok()
    } else {
        false
    };
    u8::from(ok)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeSetReceivePermission(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    device_id: JString<'_>,
    allow: jboolean,
) -> jboolean {
    let ok = (|| -> Result<bool, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let dev_s = read_jstring(&mut env, device_id)?;
        let dev_id = DeviceId::parse(&dev_s).map_err(|e| e.to_string())?;
        let (_, store, _) = load_state(&dir)?;
        let decision = if allow != 0 {
            PermissionDecision::Allow
        } else {
            PermissionDecision::Prompt
        };
        store
            .set_permission(&dev_id, Capability::TransferReceive, decision)
            .map_err(|e| e.to_string())?;
        Ok(true)
    })()
    .unwrap_or(false);
    u8::from(ok)
}
