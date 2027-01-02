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
use connect_core::{Capability, DeviceId, PermissionDecision, Visibility, normalize_device_name};
use connect_identity::{Identity, default_keystore};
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
    task: tokio::task::JoinHandle<()>,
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

static CLIPBOARD_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static INCOMING_TEXT: Mutex<Option<connect_clipboard::PendingClipboardItem>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeEnableClipboard(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    enabled: jboolean,
) {
    CLIPBOARD_ENABLED.store(enabled != 0, std::sync::atomic::Ordering::Release);
    if enabled == 0
        && let Ok(mut slot) = INCOMING_TEXT.lock()
    {
        *slot = None;
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeIncomingText(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    dismiss: JString<'_>,
) -> jstring {
    let id = read_jstring(&mut env, dismiss).unwrap_or_default();
    if let Ok(mut slot) = INCOMING_TEXT.lock()
        && let Some(item) = slot.as_ref()
    {
        if item.is_expired(connect_clipboard::now_unix()) {
            *slot = None;
        } else if id.is_empty() {
            return return_json(&mut env, &(&item.event_id, &item.origin_device));
        } else if id == item.event_id {
            return return_json(&mut env, &slot.take());
        }
    }
    return_json(&mut env, &())
}

static ROUTES: std::sync::LazyLock<Mutex<connect_transport::discovery::CandidateTracker>> =
    std::sync::LazyLock::new(Default::default);

fn send_routes(id: &DeviceId, saved: SocketAddr) -> Vec<SocketAddr> {
    let mut routes = vec![saved];
    if let Ok(mut tracker) = ROUTES.lock() {
        routes.extend(tracker.candidates_for_device(id.as_str(), Instant::now()));
    }
    routes
}

fn new_send_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "and-tx-{}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

static RECEIVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeReceivedGeneration(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jni::sys::jlong {
    RECEIVED.load(std::sync::atomic::Ordering::Acquire) as i64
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
    always_receive: bool,
    receive_text: bool,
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
        let clean_name = store
            .get_setting("device_name")
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| normalize_device_name(&raw_name));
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
    let state = read_jstring(&mut env, state_dir)
        .ok()
        .and_then(|dir| load_state(&dir).ok());
    let peers: Vec<PeerDto> = state
        .as_ref()
        .and_then(|(_, store, _)| store.list_trusted_peers().ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.revoked)
        .map(|p| PeerDto {
            device_id: p.device_id.to_string(),
            name: p.name,
            os: format!("{:?}", p.os).to_lowercase(),
            trusted: true,
            receive_text: state
                .as_ref()
                .and_then(|(_, store, _)| store.get_policy(&p.device_id).ok())
                .is_some_and(|policy| policy.is_permitted(Capability::ClipboardReceive)),
            always_receive: state
                .as_ref()
                .and_then(|(_, store, _)| store.get_policy(&p.device_id).ok())
                .is_some_and(|policy| {
                    policy.decision(Capability::TransferReceive) == PermissionDecision::Allow
                }),
            last_addr: p.last_addr,
            last_seen_unix: p.last_seen_unix,
        })
        .collect();
    return_json(&mut env, &peers)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeRenameDevice(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    peer: JString<'_>,
    new_name: JString<'_>,
) -> jstring {
    let result = (|| -> Result<ResultDto, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let id = read_jstring(&mut env, peer)?;
        let name = read_jstring(&mut env, new_name)?;
        let peer = if id.is_empty() {
            None
        } else {
            Some(DeviceId::parse(&id).map_err(|e| e.to_string())?)
        };
        let (_, store, _) = load_state(&dir)?;
        store
            .rename_device(peer.as_ref(), &name)
            .map_err(|e| e.to_string())?;
        Ok(ok_result("Name saved"))
    })();
    return_json(&mut env, &result.unwrap_or_else(err_result))
}

static STREAMS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(transfer_wire::MAX_PARALLEL_STREAMS);

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeSetHighPerformance(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    high: jboolean,
) {
    STREAMS.store(
        if high != 0 {
            transfer_wire::MAX_PARALLEL_STREAMS
        } else {
            1
        },
        std::sync::atomic::Ordering::Relaxed,
    );
}

static SENT: OnceLock<Arc<std::sync::atomic::AtomicU64>> = OnceLock::new();
fn send_counter() -> Arc<std::sync::atomic::AtomicU64> {
    SENT.get_or_init(Default::default).clone()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeSentBytes(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jni::sys::jlong {
    send_counter().load(std::sync::atomic::Ordering::Relaxed) as i64
}

async fn find_invite() -> connect_core::Result<SocketAddr> {
    use connect_transport::discovery::DiscoveryEvent;
    let (svc, mut events) = DiscoveryService::start()?;
    let found = tokio::time::timeout(Duration::from_secs(6), async {
        while let Some(event) = events.recv().await {
            if let Ok(mut tracker) = ROUTES.lock() {
                tracker.apply(event.clone(), Instant::now());
            }
            if let DiscoveryEvent::Resolved(peer) = event
                && peer.instance_hint.starts_with("ecpin-")
                && let Some(ip) = peer
                    .addrs
                    .into_iter()
                    .find(|ip| ip.is_ipv4() && !ip.is_loopback() && !ip.is_unspecified())
            {
                return Some(SocketAddr::new(ip, peer.port));
            }
        }
        None
    })
    .await;
    svc.shutdown();
    found.ok().flatten().ok_or_else(|| {
        connect_core::ConnectError::Pairing(
            "No pairing device found. Check Wi-Fi or enter the PC address.".into(),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativePairJoin(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    state_dir: JString<'_>,
    digits: JString<'_>,
    address: JString<'_>,
) -> jstring {
    let res = (|| -> Result<ResultDto, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let digits = read_jstring(&mut env, digits)?;
        let address = read_jstring(&mut env, address)?;
        let address = if address.is_empty() {
            None
        } else {
            Some(
                address
                    .parse::<SocketAddr>()
                    .map_err(|_| "Use IP:port".to_owned())?,
            )
        };
        let (identity, store, name) = load_state(&dir)?;
        let identity = Arc::new(identity);
        let rt = shared_runtime()?;
        let paired = rt
            .block_on(async move {
                let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
                let ep = TransportEndpoint::bind(bind, identity.clone())?;
                let addr = match address {
                    Some(addr) => addr,
                    None => find_invite().await?,
                };
                let (conn, peer_fp) = ep.connect(addr, None).await?;
                let invite = tokio::time::timeout(
                    Duration::from_secs(5),
                    pairing::request_invite(&conn, &digits, &peer_fp),
                )
                .await
                .map_err(|_| connect_core::ConnectError::Pairing("Invite timed out".into()))??;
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
                Ok::<_, connect_core::ConnectError>((
                    paired,
                    SocketAddr::new(addr.ip(), invite.endpoint.port()),
                ))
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
            message: format!("Paired with {}", peer.name),
            code: None,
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
    send_counter().store(0, std::sync::atomic::Ordering::Relaxed);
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
        let tx_id = new_send_id();
        let rt = shared_runtime()?;
        let wall_start = Instant::now();
        let routes = send_routes(&dev_id, addr);
        let (t, connect_ms, addr, tx_id) = rt
            .block_on(async move {
                let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
                let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
                let c_start = Instant::now();
                let conn = ep.connect_preferred(routes, &peer.fingerprint).await?;
                let connect_ms = c_start.elapsed().as_millis();
                let sources = sources
                    .into_iter()
                    .map(|path| path.map(transfer_wire::TransferSource::Path))
                    .collect();
                let t = transfer_wire::send_with_progress(
                    &conn,
                    &tx_id,
                    &items,
                    sources,
                    STREAMS.load(std::sync::atomic::Ordering::Relaxed),
                    Some(send_counter()),
                )
                .await?;
                conn.close(0u32.into(), b"done");
                // Move endpoint idle drain off the user-visible completion path.
                tokio::spawn(async move { ep.wait_idle().await });
                Ok::<_, connect_core::ConnectError>((t, connect_ms, conn.remote_address(), tx_id))
            })
            .map_err(|e| e.to_string())?;
        let total_ms = wall_start.elapsed().as_millis();
        let _ = store.update_peer_endpoint(&dev_id, &addr.to_string());
        let _ = store.record_transfer(&TransferHistoryRecord {
            transfer_id: tx_id,
            peer_id: dev_id.to_string(),
            direction: "send".into(),
            bytes_per_sec: t.average_bps(),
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
    send_counter().store(0, std::sync::atomic::Ordering::Relaxed);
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

    let tx_id = new_send_id();
    let item_count = items.len();
    let rt = shared_runtime()?;
    let wall_start = Instant::now();
    let routes = send_routes(&dev_id, addr);
    let (t, connect_ms, id, addr, stats) = rt
        .block_on(async move {
            let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
            let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
            let c_start = Instant::now();
            let conn = ep.connect_preferred(routes, &peer.fingerprint).await?;
            let connect_ms = c_start.elapsed().as_millis();
            let t = transfer_wire::send_with_progress(
                &conn,
                &tx_id,
                &items,
                sources,
                STREAMS.load(std::sync::atomic::Ordering::Relaxed),
                Some(send_counter()),
            )
            .await?;
            conn.close(0u32.into(), b"done");
            tokio::spawn(async move { ep.wait_idle().await });
            Ok::<_, connect_core::ConnectError>((
                t,
                connect_ms,
                tx_id,
                conn.remote_address(),
                conn.stats(),
            ))
        })
        .map_err(|e| e.to_string())?;
    let total_ms = wall_start.elapsed().as_millis();

    #[cfg(target_os = "android")]
    {
        // Diagnostics contain only timing and packet counts. No addresses, IDs, names or paths.
        #[link(name = "log")]
        unsafe extern "C" {
            fn __android_log_write(
                priority: i32,
                tag: *const std::ffi::c_char,
                msg: *const std::ffi::c_char,
            ) -> i32;
        }
        let path = stats.path;
        let msg = std::ffi::CString::new(format!(
            "upload bytes={} connect_ms={} offer_ms={} buffered_ms={} verified_ms={} packets={} lost={} rtt_us={} cwnd={} source_wait_ms={} acks={} tx_ios={}",
            t.bytes_sent, connect_ms, t.offer_ms, t.last_byte_ms, t.total_ms, path.sent_packets, path.lost_packets,
            path.rtt.as_micros(), path.cwnd, t.source_wait_ms, stats.frame_rx.acks, stats.udp_tx.ios)).unwrap();
        // SAFETY: both C strings remain valid through the synchronous logging call.
        unsafe {
            __android_log_write(3, c"EasyConnectPerf".as_ptr(), msg.as_ptr());
        }
    }
    let _ = store.update_peer_endpoint(&dev_id, &addr.to_string());
    let _ = store.record_transfer(&TransferHistoryRecord {
        transfer_id: id,
        peer_id: dev_id.to_string(),
        direction: "send".into(),
        bytes_per_sec: t.average_bps(),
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
        let routes = send_routes(&dev_id, addr);
        rt.block_on(async move {
            let bind: SocketAddr = "0.0.0.0:0".parse().unwrap();
            let ep = TransportEndpoint::bind(bind, Arc::new(identity))?;
            let conn = ep.connect_preferred(routes, &peer.fingerprint).await?;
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
        prev.stop.notify_one();
    }

    let Ok(rt) = shared_runtime() else {
        return -1;
    };
    let (port_tx, port_rx) = std::sync::mpsc::channel::<i32>();
    let stop = Arc::new(tokio::sync::Notify::new());
    let stop_c = stop.clone();

    let task = rt.spawn(async move {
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
        let store = Arc::new(Mutex::new(store));
        let mut mdns = DiscoveryService::start().ok().map(|(mut svc, mut events)| {
            let db = store.clone();
            tokio::spawn(async move {
                while let Some(event) = events.recv().await {
                    if let Ok(mut tracker) = ROUTES.lock() { tracker.apply(event.clone(), Instant::now()); }
                    if let connect_transport::discovery::DiscoveryEvent::Resolved(peer) = event
                        && peer.instance_hint.len() == 12
                        && let Some(ip) = peer.addrs.into_iter().find(|ip|ip.is_ipv4() && !ip.is_loopback())
                        && let Ok(db) = db.lock()
                        && let Ok(trusted) = db.list_trusted_peers()
                    {
                        // Discovery is a routing hint only. Never replace an authenticated
                        // address. Every subsequent connection pins the paired certificate.
                        for p in trusted {
                            if !p.revoked && p.last_addr.is_none() && p.device_id.as_str().starts_with(&peer.instance_hint) {
                                let _ = db.update_peer_endpoint(&p.device_id, &SocketAddr::new(ip, peer.port).to_string());
                            }
                        }
                    }
                }
            });
            let id_str = identity.device_id.to_string();
            let hint = &id_str[..id_str.len().min(12)];
            let _ = svc.advertise(hint, actual_port, Visibility::Trusted);
            svc
        });
        let _ = port_tx.send(actual_port as i32);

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
                        // The sender uses a temporary source port, not its listening address.
                        let mut policy = db.get_policy(&peer_id).unwrap_or_default();
                        if !CLIPBOARD_ENABLED.load(std::sync::atomic::Ordering::Acquire) {
                            policy.set(Capability::ClipboardReceive, PermissionDecision::Deny);
                        }
                        policy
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
                                if slot.is_some() { return false; }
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
                                let start = Instant::now();
                                while start.elapsed() < Duration::from_secs(60) && conn.close_reason().is_none() {
                                    match rx.recv_timeout(Duration::from_millis(200)) {
                                        Ok(answer) => return answer,
                                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                                        Err(_) => {}
                                    }
                                }
                                false
                            });
                            if let Ok(mut slot) = pending_offer_slot().lock() && slot.as_ref().is_some_and(|o|o.transfer_id == offer.transfer_id) {
                                *slot = None;
                            }
                            approved
                        })
                        .await;
                        if let Ok(IncomingPayload::Clipboard(item)) = &res
                            && item.origin_device == peer_id
                            && let Ok(mut slot) = INCOMING_TEXT.lock()
                            && CLIPBOARD_ENABLED.load(std::sync::atomic::Ordering::Acquire)
                        {
                            *slot = Some(item.clone());
                        }
                        if matches!(res, Ok(IncomingPayload::Transfer { .. })) {
                            RECEIVED.fetch_add(1, std::sync::atomic::Ordering::Release);
                        }
                        if let Ok(IncomingPayload::Transfer {
                            transfer_id,
                            total_bytes,
                            item_count,
                            bytes_per_sec,
                        }) = res
                            && let Ok(db) = store_c.lock()
                        {
                            let _ = db.record_transfer(&TransferHistoryRecord {
                                transfer_id,
                                peer_id: peer_id.to_string(),
                                direction: "receive".into(),
                                bytes_per_sec,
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
        *guard = Some(ListenerHandle { stop, task });
        return bound_port;
    }
    stop.notify_one();
    -1
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeListenerAlive(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jboolean {
    listener_slot()
        .lock()
        .ok()
        .is_some_and(|slot| slot.as_ref().is_some_and(|h| !h.task.is_finished())) as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_easysystem_easyconnect_NativeBridge_nativeStopListener(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) {
    if let Ok(mut guard) = listener_slot().lock()
        && let Some(prev) = guard.take()
    {
        prev.stop.notify_one();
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
    let dto = pending_pair_slot().lock().ok().and_then(|g| {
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
    clipboard: jboolean,
) -> jboolean {
    let ok = (|| -> Result<bool, String> {
        let dir = read_jstring(&mut env, state_dir)?;
        let dev_s = read_jstring(&mut env, device_id)?;
        let dev_id = DeviceId::parse(&dev_s).map_err(|e| e.to_string())?;
        let (_, store, _) = load_state(&dir)?;
        let decision = if allow != 0 {
            PermissionDecision::Allow
        } else if clipboard != 0 {
            PermissionDecision::Deny
        } else {
            PermissionDecision::Prompt
        };
        store
            .set_permission(
                &dev_id,
                if clipboard != 0 {
                    Capability::ClipboardReceive
                } else {
                    Capability::TransferReceive
                },
                decision,
            )
            .map_err(|e| e.to_string())?;
        Ok(true)
    })()
    .unwrap_or(false);
    u8::from(ok)
}
