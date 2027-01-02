//! Standalone per-user EasyConnect agent & CLI controller.

#[cfg(target_os = "windows")]
mod code_pairing;
mod consent;
#[cfg(windows)]
mod notifications;

struct Download {
    row: connect_ipc::LiveReceive,
    meter: Arc<transfer_wire::ReceiveProgress>,
}
static DOWNLOADS: std::sync::LazyLock<Mutex<std::collections::BTreeMap<u64, Download>>> =
    std::sync::LazyLock::new(Default::default);
static RECEIVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct LiveSend {
    link_bps: u64,
    progress: Arc<std::sync::atomic::AtomicU64>,
    cancel: tokio::sync::oneshot::Sender<()>,
}
static UPLOADS: std::sync::LazyLock<Mutex<std::collections::HashMap<String, LiveSend>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod remote_service;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use connect_clipboard::{DEFAULT_CLIPBOARD_TTL_SECS, PendingClipboardQueue, build_text_event};
use connect_core::{
    Capability, DeviceId, DeviceOs, PeerSummary, PermissionDecision, Visibility,
    normalize_device_name,
};
use connect_identity::{Identity, InviteRegistry, PairingInvite, default_keystore};
use connect_ipc::{
    ClipboardItemDto, IPC_VERSION, IpcRequest, IpcResponse, PermissionEntry, TransferHistoryItem,
};
use connect_storage::{LocalSendOpOutcome, LocalSendOpRecord, Store, TransferHistoryRecord};
use connect_theme::{Palette, ThemePref};
use connect_transfer::collect_sources;
use connect_transport::discovery::{CandidateTracker, DiscoveryService};
use connect_transport::{
    IncomingPayload, SessionCoordinator, TransportEndpoint, clipboard_wire, pairing,
    dispatch::receive_metered, transfer_wire,
};

fn configured_inbox(state: &std::path::Path) -> PathBuf {
    let legacy = state.join("Received");
    let preference = std::fs::read(state.join("ui-settings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|settings| settings["receive_dir"].as_str().map(PathBuf::from));
    preference
        .filter(|path| path.is_absolute() && path != &legacy)
        .or_else(dirs::download_dir)
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .unwrap_or(legacy)
}

#[cfg(test)]
#[test]
fn downloads_replaces_legacy_but_preserves_personal_folder() {
    let folder = std::env::temp_dir().join(format!(
        "easyconnect-inbox-test-{}-{}",
        std::process::id(),
        now_unix()
    ));
    std::fs::create_dir(&folder).unwrap();
    let settings = folder.join("ui-settings.json");
    let defaults = configured_inbox(&folder);
    if let Some(downloads) = dirs::download_dir() {
        assert_eq!(defaults, downloads);
    }
    for (path, expected) in [
        (folder.join("Received"), defaults),
        (folder.join("Personal"), folder.join("Personal")),
    ] {
        std::fs::write(
            &settings,
            serde_json::json!({"receive_dir":path}).to_string(),
        )
        .unwrap();
        assert_eq!(configured_inbox(&folder), expected);
    }
    std::fs::remove_file(settings).unwrap();
    std::fs::remove_dir(folder).unwrap();
}

fn default_state_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("EasyConnect");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".easyconnect");
    }
    PathBuf::from(".easyconnect-state")
}

fn load_state(state_dir: &PathBuf) -> Result<(Identity, Store, String)> {
    std::fs::create_dir_all(state_dir)?;
    let ks = default_keystore();
    let identity = Identity::load_or_create(state_dir, ks.as_ref())
        .context("failed to load or create DPAPI-protected identity")?;
    let store = Store::open(&state_dir.join("easyconnect.db"))
        .context("failed to open EasyConnect SQLite store")?;
    let name = store
        .get_setting("device_name")?
        .unwrap_or_else(|| "EasyConnect PC".to_string());
    Ok((identity, store, name))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn parse_visibility(raw: &str) -> Result<Visibility> {
    match raw.to_ascii_lowercase().as_str() {
        "off" => Ok(Visibility::Off),
        "trusted" => Ok(Visibility::Trusted),
        "pairing" => Ok(Visibility::Pairing),
        other => bail!("invalid visibility '{other}' (expected: off, trusted, pairing)"),
    }
}

fn parse_capability(raw: &str) -> Result<Capability> {
    serde_json::from_str::<Capability>(&format!("\"{}\"", raw.to_ascii_lowercase()))
        .with_context(|| format!("unknown capability '{raw}'"))
}

fn parse_decision(raw: &str) -> Result<PermissionDecision> {
    serde_json::from_str::<PermissionDecision>(&format!("\"{}\"", raw.to_ascii_lowercase()))
        .with_context(|| format!("invalid decision '{raw}' (expected: deny, prompt, allow)"))
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    let state_dir = arg_value(&args, "--state-dir")
        .map(PathBuf::from)
        .unwrap_or_else(default_state_dir);

    match cmd {
        "init" => {
            let name = arg_value(&args, "--name").unwrap_or_else(|| "EasyConnect PC".into());
            let clean = normalize_device_name(&name);
            let (id, store, _) = load_state(&state_dir)?;
            store.set_setting("device_name", &clean)?;
            println!("Initialized EasyConnect identity (DPAPI-protected on Windows)");
            println!("  State dir  : {}", state_dir.display());
            println!("  Device name: {clean}");
            println!("  Device ID  : {}", id.device_id);
            println!("  Fingerprint: {}", id.fingerprint);
        }
        "status" => {
            let (id, store, name) = load_state(&state_dir)?;
            let peers = store.list_trusted_peers()?;
            let active = peers.iter().filter(|p| !p.revoked).count();
            println!("EasyConnect status");
            println!("  Device name  : {name}");
            println!("  Device ID    : {}", id.device_id);
            println!("  Fingerprint  : {}", id.fingerprint);
            println!("  OS           : {:?}", DeviceOs::current());
            println!("  Trusted peers: {active}");
            println!("  Protocol     : easyconnect/1");
        }
        "devices" => {
            let (_id, store, _name) = load_state(&state_dir)?;
            let peers = store.list_trusted_peers()?;
            if peers.is_empty() {
                println!("No paired devices.");
            } else {
                for p in peers {
                    let state = if p.revoked { "revoked" } else { "trusted" };
                    println!("{}  {}  ({:?})  [{}]", p.device_id, p.name, p.os, state);
                }
            }
        }
        "history" => {
            let limit: usize = arg_value(&args, "--limit")
                .and_then(|s| s.parse().ok())
                .unwrap_or(20);
            let (_id, store, _name) = load_state(&state_dir)?;
            let rows = store.list_history(limit)?;
            if rows.is_empty() {
                println!("No transfer history.");
            } else {
                for r in rows {
                    let err_note = r
                        .error
                        .as_deref()
                        .map(|e| format!(" ({e})"))
                        .unwrap_or_default();
                    println!(
                        "{}  {}  {}  {} bytes  {} item(s)  [{}]{}",
                        r.transfer_id,
                        r.direction,
                        r.peer_id,
                        r.total_bytes,
                        r.item_count,
                        r.status,
                        err_note
                    );
                }
            }
        }
        "permissions" => {
            let target = args
                .get(1)
                .context("usage: easyconnect-agent permissions <device-id>")?;
            let dev_id = DeviceId::parse(target)?;
            let (_id, store, _name) = load_state(&state_dir)?;
            let policy = store.get_policy(&dev_id)?;
            println!("Permissions for {dev_id}:");
            for (cap, dec) in policy.iter() {
                println!("  {:<20} {:?}", cap.as_str(), dec);
            }
        }
        "set-permission" => {
            let target = args
                .get(1)
                .context("usage: easyconnect-agent set-permission <device-id> <capability> <deny|prompt|allow>")?;
            let cap_raw = args.get(2).context("missing capability")?;
            let dec_raw = args.get(3).context("missing decision")?;
            let dev_id = DeviceId::parse(target)?;
            let cap = parse_capability(cap_raw)?;
            let dec = parse_decision(dec_raw)?;
            let (_id, store, _name) = load_state(&state_dir)?;
            store.set_permission(&dev_id, cap, dec)?;
            println!("Updated {} for {} -> {:?}", cap.as_str(), dev_id, dec);
        }
        "revoke" => {
            let target = args
                .get(1)
                .context("usage: easyconnect-agent revoke <device-id>")?;
            let dev_id = DeviceId::parse(target)?;
            let (_id, store, _name) = load_state(&state_dir)?;
            if store.revoke_peer(&dev_id)? {
                println!("Revoked peer {dev_id}. All grants removed.");
            } else {
                println!("Peer {dev_id} not found.");
            }
        }
        "themes" => {
            println!("EasyConnect themes (ported from EasyShell):");
            for &pref in ThemePref::ALL {
                let light = Palette::resolve(pref, false, 0.38);
                let dark = Palette::resolve(pref, true, 0.38);
                println!(
                    "  {pref:?}: light bg={} border={} | dark bg={} border={} liquid={}",
                    light.window_bg.css_rgba(),
                    light.border.css_rgba(),
                    dark.window_bg.css_rgba(),
                    dark.border.css_rgba(),
                    dark.liquid
                );
            }
        }
        "pair-invite" => {
            let addr: SocketAddr = arg_value(&args, "--bind")
                .unwrap_or_else(|| "0.0.0.0:0".into())
                .parse()
                .context("invalid --bind address")?;
            let (identity, _store, name) = load_state(&state_dir)?;
            let identity = Arc::new(identity);
            let ep = TransportEndpoint::bind(addr, identity.clone())?;
            let local_addr = ep.local_addr()?;
            let invite = PairingInvite::generate(
                identity.fingerprint.clone(),
                local_addr,
                name.clone(),
                120,
            )?;
            println!("QR invite JSON (valid 120s, single-use):");
            println!("{}", invite.to_qr_json()?);

            let mut reg = InviteRegistry::default();
            reg.register(invite);
            println!("Waiting for pairing connection on {local_addr}...");
            if let Some(Ok((conn, peer_fp))) = ep.accept().await {
                let paired = pairing::pair_as_responder(
                    &conn,
                    &identity.fingerprint,
                    &name,
                    &peer_fp,
                    &mut reg,
                    |code, peer_name| {
                        println!("Pairing request from '{peer_name}'. Verify code: {code}");
                        println!("Type 'yes' to confirm:");
                        read_yes()
                    },
                )
                .await?;
                let (_, store, _) = load_state(&state_dir)?;
                store.add_trusted_peer(
                    &paired.fingerprint.device_id(),
                    &paired.name,
                    paired.os,
                    &paired.fingerprint,
                )?;
                println!(
                    "Paired with {} ({})",
                    paired.name,
                    paired.fingerprint.device_id()
                );
                let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
            }
            ep.close();
        }
        "pair-join" => {
            let qr = args
                .get(1)
                .context("usage: easyconnect-agent pair-join '<qr-json>'")?;
            let invite = PairingInvite::from_qr_json(qr)?;
            let (identity, _store, name) = load_state(&state_dir)?;
            let identity = Arc::new(identity);
            let ep = TransportEndpoint::bind("0.0.0.0:0".parse()?, identity.clone())?;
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
                    println!("Connecting to '{peer_name}'. Verify code: {code}");
                    println!("Type 'yes' to confirm:");
                    read_yes()
                },
            )
            .await?;
            let (_, store, _) = load_state(&state_dir)?;
            store.add_trusted_peer(
                &paired.fingerprint.device_id(),
                &paired.name,
                paired.os,
                &paired.fingerprint,
            )?;
            println!(
                "Paired with {} ({})",
                paired.name,
                paired.fingerprint.device_id()
            );
            conn.close(0u32.into(), b"done");
            ep.wait_idle().await;
        }
        "send" => {
            let target_addr: SocketAddr = arg_value(&args, "--to")
                .context("missing --to <ip:port>")?
                .parse()?;
            let expected_id = arg_value(&args, "--peer").context("missing --peer <device-id>")?;
            let file_arg = arg_value(&args, "--file").context("missing --file <path>")?;
            let dev_id = DeviceId::parse(&expected_id)?;
            let (identity, store, _name) = load_state(&state_dir)?;
            let peer = store
                .get_peer(&dev_id)?
                .filter(|p| !p.revoked)
                .context("peer not trusted or revoked")?;
            let (items, sources) = collect_sources(&[PathBuf::from(&file_arg)])?;
            let total_bytes: u64 = items.iter().filter(|i| !i.dir).map(|i| i.size).sum();
            let item_count = items.len() as u32;
            let ep = TransportEndpoint::bind("0.0.0.0:0".parse()?, Arc::new(identity))?;
            let (conn, _) = ep.connect(target_addr, Some(&peer.fingerprint)).await?;
            let tx_id = format!("tx-{}-{}", std::process::id(), now_unix());
            let result = transfer_wire::send_transfer_timed(&conn, &tx_id, &items, &sources).await;
            let bytes_per_sec = result.as_ref().ok().and_then(|t| t.average_bps());
            let result = result.map(|_| ());
            conn.close(0u32.into(), b"done");
            ep.wait_idle().await;
            let (status, error) = match &result {
                Ok(()) => ("ok", None),
                Err(e) => ("failed", Some(e.to_string())),
            };
            let _ = store.record_transfer(&TransferHistoryRecord {
                transfer_id: tx_id.clone(),
                bytes_per_sec,
                peer_id: dev_id.to_string(),
                direction: "send".into(),
                total_bytes,
                item_count,
                status: status.into(),
                error,
                completed_at_unix: now_unix(),
            });
            result?;
            println!("Transfer {tx_id} completed and verified.");
        }
        "clipboard-send" => {
            let target_addr: SocketAddr = arg_value(&args, "--to")
                .context("missing --to <ip:port>")?
                .parse()?;
            let expected_id = arg_value(&args, "--peer").context("missing --peer <device-id>")?;
            let text = arg_value(&args, "--text").context("missing --text <content>")?;
            let sensitive = args.iter().any(|a| a == "--sensitive");
            let dev_id = DeviceId::parse(&expected_id)?;
            let (identity, store, _name) = load_state(&state_dir)?;
            let peer = store
                .get_peer(&dev_id)?
                .filter(|p| !p.revoked)
                .context("peer not trusted or revoked")?;
            let (offer, data) = build_text_event(
                identity.device_id.clone(),
                &text,
                DEFAULT_CLIPBOARD_TTL_SECS,
                sensitive,
            )?;
            let ep = TransportEndpoint::bind("0.0.0.0:0".parse()?, Arc::new(identity))?;
            let (conn, _) = ep.connect(target_addr, Some(&peer.fingerprint)).await?;
            let res = clipboard_wire::send_clipboard(&conn, &offer, &data).await;
            conn.close(0u32.into(), b"done");
            ep.wait_idle().await;
            res?;
            println!("Clipboard event {} sent to {}.", offer.event_id, dev_id);
        }
        "listen" => {
            let bind_addr: SocketAddr = arg_value(&args, "--bind")
                .unwrap_or_else(|| "0.0.0.0:0".into())
                .parse()?;
            let override_dir = arg_value(&args, "--inbox").map(PathBuf::from);
            let inbox = override_dir
                .clone()
                .unwrap_or_else(|| configured_inbox(&state_dir));
            let initial_vis = match arg_value(&args, "--visibility") {
                Some(v) => parse_visibility(&v)?,
                None => {
                    let hidden = std::fs::read(state_dir.join("ui-settings.json"))
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                        .is_some_and(|settings| settings["visibility_mode"] == "hidden");
                    if hidden {
                        Visibility::Off
                    } else {
                        Visibility::Trusted
                    }
                }
            };
            let no_mdns = args.iter().any(|a| a == "--no-mdns");

            #[cfg(target_os = "windows")]
            let _guard = connect_ipc::win_pipe::acquire_single_instance("agent")?
                .context("another EasyConnect agent instance is already running")?;

            let (identity, store, name) = load_state(&state_dir)?;
            let identity = Arc::new(identity);
            let dev_id = identity.device_id.to_string();
            let store = Arc::new(Mutex::new(store));
            let sessions = Arc::new(SessionCoordinator::new());
            let clipboard_queue = Arc::new(Mutex::new(PendingClipboardQueue::new(32)));
            let visibility = Arc::new(Mutex::new(initial_vis));
            let remote_service = Arc::new(Mutex::new(remote_service::RemoteService::new()));
            let consent_registry = Arc::new(consent::PendingOfferRegistry::new());
            let candidates = Arc::new(Mutex::new(CandidateTracker::default()));
            let queue_wake = Arc::new(tokio::sync::Notify::new());
            let shutdown = Arc::new(tokio::sync::Notify::new());

            let ep = TransportEndpoint::bind(bind_addr, identity.clone())?;
            let local_addr = ep.local_addr()?;
            let port = local_addr.port();

            let discovery = if no_mdns {
                None
            } else {
                match DiscoveryService::start() {
                    Ok((mut svc, mut rx)) => {
                        let hint = &dev_id[..dev_id.len().min(12)];
                        if let Err(e) = svc.advertise(hint, port, initial_vis) {
                            tracing::warn!("mDNS advertise skipped: {e}");
                        }
                        let cands_c = candidates.clone();
                        let wake_c = queue_wake.clone();
                        tokio::spawn(async move {
                            while let Some(ev) = rx.recv().await {
                                if let Ok(mut tracker) = cands_c.lock() {
                                    tracker.apply(ev, Instant::now());
                                }
                                wake_c.notify_one();
                            }
                        });
                        Some(Arc::new(Mutex::new(svc)))
                    }
                    Err(e) => {
                        tracing::warn!("mDNS unavailable: {e}");
                        None
                    }
                }
            };

            println!(
                "EasyConnect agent listening on {local_addr} (inbox: {}, visibility: {:?}, mDNS: {})",
                inbox.display(),
                initial_vis,
                discovery.is_some()
            );

            #[cfg(target_os = "windows")]
            {
                let pipe_name = connect_ipc::win_pipe::current_pipe_name();
                let name_c = name.clone();
                let dev_id_c = dev_id.clone();
                let store_c = store.clone();
                let sessions_c = sessions.clone();
                let clip_c = clipboard_queue.clone();
                let id_c = identity.clone();
                let rt_handle = tokio::runtime::Handle::current();
                let vis_c = visibility.clone();
                let disc_c = discovery.clone();
                let cands_c = candidates.clone();
                let wake_c = queue_wake.clone();
                let remote_c = remote_service.clone();
                let consent_c = consent_registry.clone();
                let shutdown_c = shutdown.clone();
                let codes = code_pairing::Controller::default();
                let hint_c = dev_id[..dev_id.len().min(12)].to_string();

                std::thread::Builder::new()
                    .name("easyconnect-ipc".into())
                    .spawn(move || {
                        let _ = connect_ipc::win_pipe::serve_pipe(pipe_name, move |req| {
                            handle_ipc(
                                req,
                                &dev_id_c,
                                &name_c,
                                port,
                                &id_c,
                                &store_c,
                                &sessions_c,
                                &clip_c,
                                &rt_handle,
                                &vis_c,
                                &disc_c,
                                &cands_c,
                                &wake_c,
                                &hint_c,
                                &remote_c,
                                &consent_c,
                                &shutdown_c,
                                &codes,
                            )
                        });
                    })?;
            }

            // Background worker that drains durable queued `SendLocalFiles` jobs whenever
            // a peer appears over mDNS, reconnects, or the user enqueues a new offline send.
            {
                let store_w = store.clone();

                let cands_w = candidates.clone();
                let id_w = identity.clone();
                let wake_w = queue_wake.clone();
                let stop_w = shutdown.clone();
                tokio::spawn(async move {
                    let mut tick = tokio::time::interval(Duration::from_secs(10));
                    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        tokio::select! {
                            _ = stop_w.notified() => break,
                            _ = wake_w.notified() => {}
                            _ = tick.tick() => {}
                        }
                        drain_offline_queue(&store_w, &cands_w, &id_w).await;
                    }
                });
            }

            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        println!("Stopping EasyConnect agent (Ctrl+C).");
                        break;
                    }
                    _ = shutdown.notified() => {
                        println!("Stopping EasyConnect agent (IPC stop).");
                        break;
                    }
                    incoming = ep.accept() => {
                        let Some(Ok((conn, peer_fp))) = incoming else { continue };
                        let vis_now = *visibility.lock().unwrap_or_else(|e| e.into_inner());
                        if vis_now == Visibility::Off {
                            conn.close(2u32.into(), b"visibility off");
                            continue;
                        }
                        let peer_id = peer_fp.device_id();
                        let policy = {
                            let Ok(db) = store.lock() else { continue };
                            if !db.is_trusted_fingerprint(&peer_fp).unwrap_or(false) {
                                conn.close(2u32.into(), b"untrusted peer");
                                continue;
                            }
                            // Never cache an incoming connection’s ephemeral source port.
                            db.get_policy(&peer_id).unwrap_or_default()
                        };

                        sessions.register(peer_id.clone(), conn.clone());
                        queue_wake.notify_one();
                        let inbox_c = override_dir.clone().unwrap_or_else(||configured_inbox(&state_dir));
                        let store_c = store.clone();
                        let sessions_c = sessions.clone();
                        let clip_c = clipboard_queue.clone();
                        let consent_c = consent_registry.clone();
                        let peer_name = store_c
                            .lock()
                            .ok()
                            .and_then(|db| db.get_peer(&peer_id).ok().flatten())
                            .map(|p| p.name)
                            .unwrap_or_else(|| peer_id.to_string());
                        tokio::spawn(async move {
                            let meter = Arc::new(transfer_wire::ReceiveProgress::default());
                            let key = conn.stable_id() as u64;
                            let res = receive_metered(&conn, &inbox_c, &policy, |offer| {
                                let track = || {
                                    DOWNLOADS.lock().unwrap().insert(key, Download {
                                        row: connect_ipc::LiveReceive {
                                            id: key, peer: peer_name.clone(), items: offer.items.len(),
                                            total: offer.total_bytes, received: 0, bytes_per_sec: None,
                                        },
                                        meter: meter.clone(),
                                    });
                                };
                                if policy.decision(Capability::TransferReceive)
                                    == PermissionDecision::Allow
                                {
                                    println!(
                                        "Auto-accepted transfer {} ({} bytes, {} items) from {peer_id}",
                                        offer.transfer_id,
                                        offer.total_bytes,
                                        offer.items.len(),
                                    );
                                    track();
                                    return true;
                                }
                                let rx = consent_c.register_incoming(
                                    offer.transfer_id.clone(),
                                    peer_id.to_string(),
                                    peer_name.clone(),
                                    offer.items.len() as u32,
                                    offer.total_bytes,
                                    now_unix(),
                                    consent::DEFAULT_OFFER_EXPIRY_SECS,
                                );
                                println!(
                                    "Awaiting approval for transfer {} ({} bytes, {} items) from {peer_id} (expires in {}s)",
                                    offer.transfer_id,
                                    offer.total_bytes,
                                    offer.items.len(),
                                    consent::DEFAULT_OFFER_EXPIRY_SECS
                                );
                                #[cfg(windows)]
                                {
                                    let offer_id_cb = offer.transfer_id.clone();
                                    let consent_cb = consent_c.clone();
                                    notifications::show_incoming_offer(
                                        &offer.transfer_id,
                                        &peer_name,
                                        offer.items.len(),
                                        offer.total_bytes,
                                        move |accepted| {
                                            let decision = if accepted {
                                                connect_ipc::ConsentDecision::Accept
                                            } else {
                                                connect_ipc::ConsentDecision::Reject
                                            };
                                            let _ = consent_cb.decide_offer(
                                                &offer_id_cb,
                                                decision,
                                                None,
                                                now_unix(),
                                            );
                                        },
                                    );
                                }
                                let approved = tokio::task::block_in_place(|| {
                                    consent_c.wait_decision(
                                        &offer.transfer_id,
                                        rx,
                                        Duration::from_secs(
                                            consent::DEFAULT_OFFER_EXPIRY_SECS as u64,
                                        ),
                                    )
                                });
                                #[cfg(windows)]
                                notifications::remove(&format!("offer-{}", offer.transfer_id));
                                if !approved {
                                    println!(
                                        "Transfer {} from {peer_id} declined or expired; no files written.",
                                        offer.transfer_id
                                    );
                                }
                                if approved { track(); }
                                approved
                            }, meter.clone())
                            .await;
                            DOWNLOADS.lock().unwrap().remove(&key);
                            match &res {
                                Ok(IncomingPayload::Transfer {
                                    transfer_id: tx,
                                    total_bytes: bytes,
                                    item_count: count,
                                    bytes_per_sec,
                                }) => {
                                    println!("Received {tx}: {bytes} bytes in {count} item(s)");
                                    if let Ok(db) = store_c.lock() {
                                        let _ = db.clear_journal(tx);
                                        let _ = db.record_transfer(&TransferHistoryRecord {
                                            transfer_id: tx.clone(),
                                            bytes_per_sec: *bytes_per_sec,
                                            peer_id: peer_id.to_string(),
                                            direction: "receive".into(),
                                            total_bytes: *bytes,
                                            item_count: *count as u32,
                                            status: "ok".into(),
                                            error: None,
                                            completed_at_unix: now_unix(),
                                        });
                                    }
                                    #[cfg(windows)]
                                    notifications::show_received(
                                        &peer_name,
                                        *count,
                                        *bytes,
                                        inbox_c.clone(),
                                    );
                                    RECEIVED.fetch_add(1, std::sync::atomic::Ordering::Release);
                                }
                                Ok(IncomingPayload::Clipboard(item)) => {
                                    if item.origin_device == peer_id && let Ok(mut q) = clip_c.lock()
                                        && q.push(item.clone(), now_unix())
                                    {
                                        tracing::debug!("Queued an EasyClip item");
                                        #[cfg(windows)]
                                        notifications::show_clipboard(&peer_name, &item.text);
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!("incoming session failed: {e}");
                                    // Do not record rejected clipboard events in file transfer history.
                                    if !e.to_string().contains("clipboard")
                                        && let Ok(db) = store_c.lock()
                                    {
                                        let _ = db.record_transfer(&TransferHistoryRecord {
                                            bytes_per_sec: None,
                                            transfer_id: format!("rx-err-{}", now_unix()),
                                            peer_id: peer_id.to_string(),
                                            direction: "receive".into(),
                                            total_bytes: 0,
                                            item_count: 0,
                                            status: "failed".into(),
                                            error: Some(e.to_string()),
                                            completed_at_unix: now_unix(),
                                        });
                                    }
                                }
                            }
                            let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
                            sessions_c.unregister(&peer_id, &conn);
                        });
                    }
                }
            }
            sessions.close_all(b"agent stopping");
            if let Some(disc_arc) = discovery
                && let Ok(disc) = Arc::try_unwrap(disc_arc)
                && let Ok(svc) = disc.into_inner()
            {
                svc.shutdown();
            }
            ep.close();
        }
        "ipc-ping" => send_and_print_ipc(IpcRequest::Status)?,
        "ipc-peers" => send_and_print_ipc(IpcRequest::ListPeers)?,
        "ipc-history" => {
            let limit = arg_value(&args, "--limit")
                .and_then(|s| s.parse().ok())
                .unwrap_or(20);
            send_and_print_ipc(IpcRequest::History { limit })?;
        }
        "ipc-revoke" => {
            let id = args
                .get(1)
                .context("usage: easyconnect-agent ipc-revoke <device-id>")?;
            send_and_print_ipc(IpcRequest::Revoke {
                device_id: id.clone(),
            })?;
        }
        "ipc-clipboard" => send_and_print_ipc(IpcRequest::ListIncomingClipboard)?,
        "ipc-clipboard-clear" => send_and_print_ipc(IpcRequest::ClearIncomingClipboard)?,
        "stop" => send_and_print_ipc(IpcRequest::Stop)?,
        _ => {
            println!("EasyConnect agent (easyconnect/1)");
            println!("Commands:");
            println!("  init --name <name>               Create DPAPI-protected local identity");
            println!("  status                           Show identity and trust status");
            println!("  devices                          List trusted/revoked peers");
            println!("  history [--limit N]              Show transfer history from SQLite");
            println!("  permissions <device-id>          Show capability grants for a peer");
            println!("  set-permission <id> <cap> <dec>  Set deny|prompt|allow for a capability");
            println!("  revoke <device-id>               Revoke a trusted peer offline");
            println!("  themes                           List EasyShell-compatible theme presets");
            println!("  pair-invite [--bind ip:port]     Generate single-use QR invite and wait");
            println!("  pair-join '<qr-json>'            Pair using scanned QR invite");
            println!(
                "  listen [--bind ip:port] [--inbox dir] [--visibility off|trusted|pairing] [--no-mdns]"
            );
            println!("  send --to ip:port --peer id --file path  Send verified file/folder");
            println!(
                "  clipboard-send --to ip:port --peer id --text txt  Send EasyClip text event"
            );
            println!(
                "  ipc-ping | ipc-peers | ipc-history | ipc-clipboard | ipc-clipboard-clear | ipc-revoke <id> | stop"
            );
            println!("Global flags:");
            println!("  --state-dir <path>               Override default state directory");
        }
    }

    Ok(())
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn handle_ipc(
    req: IpcRequest,
    dev_id: &str,
    dev_name: &str,
    port: u16,
    identity: &Arc<Identity>,
    store: &Arc<Mutex<Store>>,
    sessions: &Arc<SessionCoordinator>,
    clipboard_queue: &Arc<Mutex<PendingClipboardQueue>>,
    rt_handle: &tokio::runtime::Handle,
    visibility: &Arc<Mutex<Visibility>>,
    discovery: &Option<Arc<Mutex<DiscoveryService>>>,
    candidates: &Arc<Mutex<CandidateTracker>>,
    queue_wake: &Arc<tokio::sync::Notify>,
    mdns_hint: &str,
    remote_service: &Arc<Mutex<remote_service::RemoteService>>,
    consent_registry: &Arc<consent::PendingOfferRegistry>,
    shutdown: &Arc<tokio::sync::Notify>,
    codes: &code_pairing::Controller,
) -> IpcResponse {
    match req {
        IpcRequest::StartPairing
        | IpcRequest::PairStatus { .. }
        | IpcRequest::DecidePair { .. } => codes
            .handle(req, rt_handle, identity, store, port, dev_name)
            .unwrap_or_else(|e| IpcResponse::Error {
                message: e.to_string(),
            }),
        IpcRequest::RenameDevice { device_id, name } => {
            let result = (|| -> Result<()> {
                let id = device_id.as_deref().map(DeviceId::parse).transpose()?;
                store
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Storage unavailable"))?
                    .rename_device(id.as_ref(), &name)?;
                Ok(())
            })();
            match result {
                Ok(()) => IpcResponse::Ok {
                    message: "Name saved".into(),
                },
                Err(e) => IpcResponse::Error {
                    message: e.to_string(),
                },
            }
        }
        IpcRequest::ListLocalSends => {
            let Ok(db) = store.lock() else {
                return IpcResponse::Error {
                    message: "Storage unavailable".into(),
                };
            };
            let Ok(active) = db.active_local_sends() else {
                return IpcResponse::Error {
                    message: "Could not read queue".into(),
                };
            };
            let uploads = UPLOADS.lock().unwrap();
            let jobs = active
                .into_iter()
                .filter(|rec| rec.state == "queued" || uploads.contains_key(&rec.transfer_id))
                .map(|rec| connect_ipc::LocalSendSummary {
                    operation_id: rec.operation_id,
                    transfer_id: rec.transfer_id,
                    device_id: rec.device_id,
                    item_count: rec.item_count,
                    total_bytes: rec.total_bytes,
                    revision: rec.revision,
                })
                .collect();
            IpcResponse::LocalSends { jobs }
        }
        IpcRequest::ListReceives => IpcResponse::Receives {
            generation: RECEIVED.load(std::sync::atomic::Ordering::Acquire),
            rows: DOWNLOADS.lock().unwrap().values().map(|d| {
                let mut row = d.row.clone();
                (row.received, row.bytes_per_sec) = d.meter.snapshot();
                row
            }).collect(),
        },
        IpcRequest::LocalSendStatus { operation_id } => {
            let rec = store
                .lock()
                .ok()
                .and_then(|db| db.get_local_send_operation(&operation_id).ok().flatten());
            match rec {
                Some(rec) => {
                    let (sent, link_bps) = UPLOADS
                        .lock()
                        .unwrap()
                        .get(&rec.transfer_id)
                        .map(|s| (s.progress.load(std::sync::atomic::Ordering::Relaxed), s.link_bps))
                        .unwrap_or_default();
                    IpcResponse::LocalSendState {
                        link_bps,
                        state: rec.state,
                        sent,
                    }
                }
                None => IpcResponse::Error {
                    message: "Send not found".into(),
                },
            }
        }
        IpcRequest::Ping => IpcResponse::Pong {
            version: IPC_VERSION,
        },
        IpcRequest::Status => {
            let trusted_count = store
                .lock()
                .ok()
                .and_then(|db| db.list_trusted_peers().ok())
                .map(|p| p.into_iter().filter(|r| !r.revoked).count())
                .unwrap_or(0);
            let pending_clipboard = clipboard_queue
                .lock()
                .map(|mut q| q.list(now_unix()).len())
                .unwrap_or(0);
            let vis = *visibility.lock().unwrap_or_else(|e| e.into_inner());
            IpcResponse::Status {
                version: IPC_VERSION,
                device_id: dev_id.to_string(),
                device_name: store
                    .lock()
                    .ok()
                    .and_then(|db| db.get_setting("device_name").ok().flatten())
                    .unwrap_or_else(|| dev_name.to_string()),
                visibility: vis,
                trusted_count,
                active_sessions: sessions.active_peer_count(),
                pending_clipboard,
                listening_port: Some(port),
            }
        }
        IpcRequest::ListPeers => {
            let now = Instant::now();
            let peers = store
                .lock()
                .ok()
                .and_then(|db| db.list_trusted_peers().ok())
                .unwrap_or_default()
                .into_iter()
                .map(|p| {
                    let discovered_addr = candidates.lock().ok().and_then(|mut t| {
                        t.candidates_for_device(p.device_id.as_str(), now)
                            .first()
                            .map(ToString::to_string)
                    });
                    PeerSummary {
                        online: !p.revoked && sessions.is_online(&p.device_id),
                        trusted: !p.revoked,
                        last_addr: p.last_addr.or(discovered_addr),
                        id: p.device_id,
                        name: p.name,
                        os: p.os,
                        last_seen_unix: p.last_seen_unix,
                    }
                })
                .collect();
            IpcResponse::Peers { peers }
        }
        IpcRequest::History { limit } => {
            let items = store
                .lock()
                .ok()
                .and_then(|db| db.list_history(limit.min(500)).ok())
                .unwrap_or_default()
                .into_iter()
                .map(|r| TransferHistoryItem {
                    bytes_per_sec: r.bytes_per_sec,
                    transfer_id: r.transfer_id,
                    peer_id: r.peer_id,
                    direction: r.direction,
                    total_bytes: r.total_bytes,
                    item_count: r.item_count,
                    status: r.status,
                    error: r.error,
                    completed_at_unix: r.completed_at_unix,
                })
                .collect();
            IpcResponse::History { items }
        }
        IpcRequest::Revoke { device_id } => match DeviceId::parse(&device_id) {
            Ok(id) => {
                let removed = store
                    .lock()
                    .ok()
                    .and_then(|db| db.revoke_peer(&id).ok())
                    .unwrap_or(false);
                let killed = sessions.revoke_and_close(&id);
                IpcResponse::Ok {
                    message: format!("revoked={removed}, closed_sessions={killed}"),
                }
            }
            Err(e) => IpcResponse::Error {
                message: e.to_string(),
            },
        },
        IpcRequest::GetPermissions { device_id } => match DeviceId::parse(&device_id) {
            Ok(id) => {
                let entries = store
                    .lock()
                    .ok()
                    .and_then(|db| db.get_policy(&id).ok())
                    .map(|p| {
                        p.iter()
                            .map(|(&capability, &decision)| PermissionEntry {
                                capability,
                                decision,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                IpcResponse::Permissions {
                    device_id: id.to_string(),
                    entries,
                }
            }
            Err(e) => IpcResponse::Error {
                message: e.to_string(),
            },
        },
        IpcRequest::SetPermission {
            device_id,
            capability,
            decision,
        } => match DeviceId::parse(&device_id) {
            Ok(id) => match store
                .lock()
                .ok()
                .and_then(|db| db.set_permission(&id, capability, decision).ok())
            {
                Some(()) => IpcResponse::Ok {
                    message: format!("{} -> {:?}", capability.as_str(), decision),
                },
                None => IpcResponse::Error {
                    message: "failed to update permission".into(),
                },
            },
            Err(e) => IpcResponse::Error {
                message: e.to_string(),
            },
        },
        IpcRequest::SetVisibility { visibility: next } => {
            *visibility.lock().unwrap_or_else(|e| e.into_inner()) = next;
            if let Some(disc) = discovery
                && let Ok(mut svc) = disc.lock()
            {
                let _ = svc.advertise(mdns_hint, port, next);
            }
            IpcResponse::Ok {
                message: format!("visibility={next:?}"),
            }
        }
        IpcRequest::SendClipboard {
            peer_id,
            addr,
            text,
            sensitive_hint,
        } => {
            let Ok(target_id) = DeviceId::parse(&peer_id) else {
                return IpcResponse::Error {
                    message: "invalid peer_id".into(),
                };
            };
            let Ok(target_addr) = addr.parse::<SocketAddr>() else {
                return IpcResponse::Error {
                    message: "invalid target address".into(),
                };
            };
            let peer = store
                .lock()
                .ok()
                .and_then(|db| db.get_peer(&target_id).ok().flatten())
                .filter(|p| !p.revoked);
            let Some(peer) = peer else {
                return IpcResponse::Error {
                    message: "peer not trusted or revoked".into(),
                };
            };
            let (offer, data) = match build_text_event(
                identity.device_id.clone(),
                &text,
                DEFAULT_CLIPBOARD_TTL_SECS,
                sensitive_hint,
            ) {
                Ok(pair) => pair,
                Err(e) => {
                    return IpcResponse::Error {
                        message: e.to_string(),
                    };
                }
            };
            let id_c = identity.clone();
            let send_res = rt_handle.block_on(async move {
                let ep = TransportEndpoint::bind("0.0.0.0:0".parse().unwrap(), id_c)?;
                let (conn, _) = ep.connect(target_addr, Some(&peer.fingerprint)).await?;
                let res = clipboard_wire::send_clipboard(&conn, &offer, &data).await;
                conn.close(0u32.into(), b"done");
                ep.wait_idle().await;
                res.map(|()| offer.event_id)
            });
            match send_res {
                Ok(event_id) => IpcResponse::Ok {
                    message: format!("clipboard_sent={event_id}"),
                },
                Err(e) => IpcResponse::Error {
                    message: e.to_string(),
                },
            }
        }
        IpcRequest::ListIncomingClipboard => {
            let now = now_unix();
            let items = clipboard_queue
                .lock()
                .map(|mut q| q.list(now))
                .unwrap_or_default()
                .into_iter()
                .map(|item| {
                    let origin_name = store
                        .lock()
                        .ok()
                        .and_then(|db| db.get_peer(&item.origin_device).ok().flatten())
                        .map(|p| p.name);
                    ClipboardItemDto {
                        event_id: item.event_id,
                        origin_device: item.origin_device.to_string(),
                        origin_name,
                        mime_type: item.mime_type,
                        text: item.text,
                        received_at_unix: item.received_at_unix,
                        expires_at_unix: item.expires_at_unix,
                    }
                })
                .collect();
            IpcResponse::IncomingClipboard { items }
        }
        IpcRequest::ClearIncomingClipboard => {
            if let Ok(mut q) = clipboard_queue.lock() {
                q.clear();
            }
            IpcResponse::Ok {
                message: "clipboard queue cleared".into(),
            }
        }
        IpcRequest::ListRemoteRoots { device_id } => {
            let Ok(id) = DeviceId::parse(&device_id) else {
                return IpcResponse::Error {
                    message: "invalid device_id".into(),
                };
            };
            let allowed = store.lock().ok().is_some_and(|db| {
                db.get_peer(&id).ok().flatten().is_some_and(|p| !p.revoked)
                    && db
                        .get_policy(&id)
                        .ok()
                        .is_some_and(|policy| policy.is_permitted(Capability::RemoteFilesRead))
            });
            if !allowed {
                return IpcResponse::Error {
                    message: "remote_files_read grant required for this peer".into(),
                };
            }
            match remote_service.lock() {
                Ok(svc) => IpcResponse::RemoteRoots {
                    device_id,
                    roots: svc.list_roots(),
                },
                Err(_) => IpcResponse::Error {
                    message: "remote service lock poisoned".into(),
                },
            }
        }
        IpcRequest::ListRemotePage {
            device_id,
            root_id,
            parent_id,
            cursor,
            limit,
        } => {
            let Ok(id) = DeviceId::parse(&device_id) else {
                return IpcResponse::Error {
                    message: "invalid device_id".into(),
                };
            };
            let allowed = store.lock().ok().is_some_and(|db| {
                db.get_peer(&id).ok().flatten().is_some_and(|p| !p.revoked)
                    && db
                        .get_policy(&id)
                        .ok()
                        .is_some_and(|policy| policy.is_permitted(Capability::RemoteFilesRead))
            });
            if !allowed {
                return IpcResponse::Error {
                    message: "remote_files_read grant required for this peer".into(),
                };
            }
            match remote_service
                .lock()
                .map_err(|_| "remote service lock poisoned".to_string())
                .and_then(|mut svc| {
                    svc.list_page(&root_id, parent_id.as_deref(), cursor.as_deref(), limit)
                }) {
                Ok((entries, next_cursor)) => IpcResponse::RemotePage {
                    device_id,
                    root_id,
                    entries,
                    next_cursor,
                },
                Err(message) => IpcResponse::Error { message },
            }
        }
        IpcRequest::StatRemoteItem {
            device_id,
            root_id,
            item_id,
        } => {
            let Ok(id) = DeviceId::parse(&device_id) else {
                return IpcResponse::Error {
                    message: "invalid device_id".into(),
                };
            };
            let allowed = store.lock().ok().is_some_and(|db| {
                db.get_peer(&id).ok().flatten().is_some_and(|p| !p.revoked)
                    && db
                        .get_policy(&id)
                        .ok()
                        .is_some_and(|policy| policy.is_permitted(Capability::RemoteFilesRead))
            });
            if !allowed {
                return IpcResponse::Error {
                    message: "remote_files_read grant required for this peer".into(),
                };
            }
            match remote_service
                .lock()
                .map_err(|_| "remote service lock poisoned".to_string())
                .and_then(|svc| svc.stat_item(&root_id, &item_id))
            {
                Ok(entry) => IpcResponse::RemoteStat {
                    device_id,
                    root_id,
                    entry,
                },
                Err(message) => IpcResponse::Error { message },
            }
        }
        IpcRequest::PreviewRemoteItem {
            device_id,
            root_id,
            item_id,
            max_bytes,
        } => {
            let Ok(id) = DeviceId::parse(&device_id) else {
                return IpcResponse::Error {
                    message: "invalid device_id".into(),
                };
            };
            let allowed = store.lock().ok().is_some_and(|db| {
                db.get_peer(&id).ok().flatten().is_some_and(|p| !p.revoked)
                    && db
                        .get_policy(&id)
                        .ok()
                        .is_some_and(|policy| policy.is_permitted(Capability::RemoteFilesRead))
            });
            if !allowed {
                return IpcResponse::Error {
                    message: "remote_files_read grant required for this peer".into(),
                };
            }
            match remote_service
                .lock()
                .map_err(|_| "remote service lock poisoned".to_string())
                .and_then(|svc| svc.preview_item(&root_id, &item_id, max_bytes))
            {
                Ok(IpcResponse::RemotePreview {
                    root_id,
                    item_id,
                    mime_type,
                    data_base64,
                    truncated,
                    ..
                }) => IpcResponse::RemotePreview {
                    device_id,
                    root_id,
                    item_id,
                    mime_type,
                    data_base64,
                    truncated,
                },
                Ok(other) => other,
                Err(message) => IpcResponse::Error { message },
            }
        }
        IpcRequest::OfferTransfer {
            device_id,
            expected_size,
            expected_sha256,
            ..
        } => {
            let Ok(id) = DeviceId::parse(&device_id) else {
                return IpcResponse::Error {
                    message: "invalid device_id".into(),
                };
            };
            let allowed = store.lock().ok().is_some_and(|db| {
                db.get_peer(&id).ok().flatten().is_some_and(|p| !p.revoked)
                    && db.get_policy(&id).ok().is_some_and(|policy| {
                        policy.is_permitted(Capability::TransferSend)
                            || policy.is_permitted(Capability::TransferReceive)
                    })
            });
            if !allowed {
                return IpcResponse::Error {
                    message: "transfer grant required for this peer".into(),
                };
            }
            match remote_service.lock() {
                Ok(mut svc) => {
                    // Bind the transfer record to this peer's transfer policy grant until
                    // per-grant IDs are persisted in connect-storage.
                    let grant_id = format!("transfer:{id}");
                    let transfer_id =
                        svc.offer_transfer(device_id, grant_id, expected_size, expected_sha256);
                    IpcResponse::TransferOffered { transfer_id }
                }
                Err(_) => IpcResponse::Error {
                    message: "remote service lock poisoned".into(),
                },
            }
        }
        IpcRequest::AcceptTransfer { transfer_id } => match remote_service.lock() {
            Ok(mut svc) => svc.accept_transfer(&transfer_id),
            Err(_) => IpcResponse::Error {
                message: "remote service lock poisoned".into(),
            },
        },
        IpcRequest::CancelTransfer { transfer_id } => {
            {
                let Ok(db) = store.lock() else {
                    return IpcResponse::Error {
                        message: "Storage unavailable".into(),
                    };
                };
                match db.cancel_local_send(&transfer_id) {
                    Ok(true) => {
                        if let Some(live) = UPLOADS.lock().unwrap().remove(&transfer_id) {
                            let _ = live.cancel.send(());
                        }
                        return IpcResponse::Ok {
                            message: "Transfer cancelled".into(),
                        };
                    }
                    Err(e) => {
                        return IpcResponse::Error {
                            message: e.to_string(),
                        };
                    }
                    Ok(false) => {}
                }
            }
            match remote_service.lock() {
                Ok(mut svc) => svc.cancel_transfer(&transfer_id),
                Err(_) => IpcResponse::Error {
                    message: "Remote service unavailable".into(),
                },
            }
        }
        IpcRequest::ResumeTransfer {
            transfer_id,
            peer_id,
            grant_id,
            expected_sha256,
        } => {
            let peer_still_permitted = DeviceId::parse(&peer_id).ok().is_some_and(|id| {
                store.lock().ok().is_some_and(|db| {
                    db.get_peer(&id).ok().flatten().is_some_and(|p| !p.revoked)
                        && db.get_policy(&id).ok().is_some_and(|policy| {
                            policy.is_permitted(Capability::TransferSend)
                                || policy.is_permitted(Capability::TransferReceive)
                        })
                })
            });
            match remote_service.lock() {
                Ok(mut svc) => svc.resume_transfer(
                    &transfer_id,
                    &peer_id,
                    &grant_id,
                    &expected_sha256,
                    peer_still_permitted,
                ),
                Err(_) => IpcResponse::Error {
                    message: "remote service lock poisoned".into(),
                },
            }
        }
        IpcRequest::TransferStatus { transfer_id } => match remote_service.lock() {
            Ok(svc) => svc.transfer_status(&transfer_id),
            Err(_) => IpcResponse::Error {
                message: "remote service lock poisoned".into(),
            },
        },
        IpcRequest::SendLocalFiles {
            request_id,
            operation_id,
            device_id,
            paths,
        } => {
            if operation_id.trim().is_empty() {
                return IpcResponse::Error {
                    message: "invalid_path: operation_id is required".into(),
                };
            }
            let Ok(target_id) = DeviceId::parse(&device_id) else {
                return IpcResponse::Error {
                    message: "denied: invalid device_id".into(),
                };
            };
            let allowed = store.lock().ok().is_some_and(|db| {
                db.get_peer(&target_id)
                    .ok()
                    .flatten()
                    .is_some_and(|p| !p.revoked)
                    && db
                        .get_policy(&target_id)
                        .ok()
                        .is_some_and(|policy| policy.is_permitted(Capability::TransferSend))
            });
            if !allowed {
                return IpcResponse::Error {
                    message: "denied: transfer_send grant required for this peer".into(),
                };
            }
            let (canonical_paths, total_bytes) = match consent::validate_local_send_paths(&paths) {
                Ok(v) => v,
                Err((code, msg)) => {
                    return IpcResponse::Error {
                        message: format!("{code}: {msg}"),
                    };
                }
            };
            let fp = consent::request_fingerprint(&target_id.to_string(), &canonical_paths);
            let now = now_unix();
            let candidate_tx_id = format!(
                "tx-{}",
                &consent::request_fingerprint(&operation_id, &canonical_paths)[..24]
            );
            let record = LocalSendOpRecord {
                operation_id: operation_id.clone(),
                request_fingerprint: fp,
                transfer_id: candidate_tx_id,
                device_id: target_id.to_string(),
                item_count: canonical_paths.len() as u32,
                total_bytes,
                revision: 1,
                state: "queued".into(),
                created_at_unix: now,
                updated_at_unix: now,
            };
            let outcome = store
                .lock()
                .ok()
                .and_then(|db| db.create_or_get_local_send_operation(&record).ok());
            match outcome {
                Some(LocalSendOpOutcome::Created(rec)) => {
                    // Persist source paths so the offline worker can send when the peer returns.
                    let raw_paths: Vec<String> = canonical_paths
                        .iter()
                        .map(|p| p.to_string_lossy().to_string())
                        .collect();
                    if let Ok(db) = store.lock() {
                        if let Err(e) = db.save_local_send_sources(&rec.operation_id, &raw_paths) {
                            let _ = db.update_local_send_state(&rec.operation_id, "failed");
                            return IpcResponse::Error {
                                message: e.to_string(),
                            };
                        }
                    }
                    // Inbound connections carry one offer only. Dial the listener
                    // independently so both devices can send and receive at once.
                    queue_wake.notify_one();
                    IpcResponse::TransferQueued {
                        request_id,
                        operation_id: rec.operation_id,
                        transfer_id: rec.transfer_id,
                        revision: rec.revision,
                        deduplicated: false,
                        state: Some(rec.state),
                    }
                }
                Some(LocalSendOpOutcome::Deduplicated(rec)) => IpcResponse::TransferQueued {
                    request_id,
                    operation_id: rec.operation_id,
                    transfer_id: rec.transfer_id,
                    revision: rec.revision,
                    deduplicated: true,
                    state: Some(rec.state),
                },
                Some(LocalSendOpOutcome::Conflict { .. }) => IpcResponse::Error {
                    message:
                        "idempotency_conflict: operation_id already bound to a different request"
                            .into(),
                },
                None => IpcResponse::Error {
                    message: "busy: failed to persist local send operation".into(),
                },
            }
        }
        IpcRequest::GetTransferByOperation {
            request_id,
            operation_id,
        } => match store
            .lock()
            .ok()
            .and_then(|db| db.get_local_send_operation(&operation_id).ok().flatten())
        {
            Some(rec) => IpcResponse::TransferQueued {
                request_id,
                operation_id: rec.operation_id,
                transfer_id: rec.transfer_id,
                revision: rec.revision,
                deduplicated: true,
                state: Some(rec.state),
            },
            None => IpcResponse::Error {
                message: "not_found: no operation found for operation_id".into(),
            },
        },
        IpcRequest::ListPendingOffers { request_id } => IpcResponse::PendingOffers {
            request_id,
            offers: consent_registry.list_pending(now_unix()),
        },
        IpcRequest::ClaimOffer {
            request_id,
            offer_id,
            owner,
            lease_secs,
        } => match consent_registry.claim_offer(&offer_id, owner, lease_secs, now_unix()) {
            Ok(outcome) => IpcResponse::OfferClaimed {
                request_id,
                offer_id,
                claimed: outcome.claimed,
                owner: outcome.owner,
                claim_expires_at_unix: outcome.claim_expires_at_unix,
            },
            Err(e) => IpcResponse::Error {
                message: format!("{}: {}", e.code(), e.message()),
            },
        },
        IpcRequest::DecideOffer {
            request_id,
            operation_id,
            offer_id,
            decision,
            owner,
        } => match consent_registry.decide_offer(&offer_id, decision, owner, now_unix()) {
            Ok(outcome) => IpcResponse::OfferDecided {
                request_id,
                operation_id,
                offer_id,
                state: outcome.state,
                already_decided: outcome.already_decided,
            },
            Err(e) => IpcResponse::Error {
                message: format!("{}: {}", e.code(), e.message()),
            },
        },
        IpcRequest::Stop => {
            shutdown.notify_waiters();
            IpcResponse::Stopping
        }
    }
}

async fn execute_local_send_job(
    store: Arc<Mutex<Store>>,
    conn: connect_transport::Connection,
    op_id: String,
    tx_id: String,
    peer_s: String,
    paths_w: Vec<PathBuf>,
) {
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    let progress = Arc::new(std::sync::atomic::AtomicU64::new(0));
    {
        let Ok(db) = store.lock() else { return };
        if !db.claim_local_send(&op_id).unwrap_or(false) {
            return;
        }
        UPLOADS.lock().unwrap().insert(
            tx_id.clone(),
            LiveSend {
                #[cfg(windows)]
                link_bps: connect_transport::link_bps(conn.remote_address()),
                #[cfg(not(windows))]
                link_bps: 0,
                progress: progress.clone(),
                cancel,
            },
        );
    }
    let result = match collect_sources(&paths_w).map_err(|err| match err {
        connect_core::ConnectError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound =>
            connect_core::ConnectError::Protocol("A selected file or folder moved or was removed. Select it again.".into()),
        other => other,
    }) {
        Ok((items, sources)) => {
            let total: u64 = items.iter().map(|i| i.size).sum();
            let sources = sources
                .into_iter()
                .map(|path| path.map(transfer_wire::TransferSource::Path))
                .collect();
            tokio::select! {
                biased;
                _ = cancelled => {
                    conn.close(1u32.into(), b"cancelled");
                    return;
                }
                result = transfer_wire::send_with_progress(&conn, &tx_id, &items, sources,
                    transfer_wire::MAX_PARALLEL_STREAMS, Some(progress)) => result.map(|t|(total, items.len() as u32, t.average_bps())),
            }
        }
        Err(e) => Err(e),
    };
    if let Ok(db) = store.lock() {
        if UPLOADS.lock().unwrap().remove(&tx_id).is_none() {
            return;
        }
        #[cfg(windows)]
        let notification = match &result {
            Ok((_, count, _)) => ("Files sent", format!("{count} item(s) delivered")),
            Err(_) => ("Transfer failed", "Open EasyConnect Activity for details.".to_owned()),
        };
        match result {
            Ok((bytes, count, bytes_per_sec)) => {
                let _ = db.update_local_send_state(&op_id, "completed");
                let _ = db.record_transfer(&TransferHistoryRecord {
                    transfer_id: tx_id,
                    peer_id: peer_s,
                    direction: "send".into(),
                    total_bytes: bytes,
                    bytes_per_sec,
                    item_count: count,
                    status: "ok".into(),
                    error: None,
                    completed_at_unix: now_unix(),
                });
            }
            Err(e) => {
                let _ = db.update_local_send_state(&op_id, "failed");
                let _ = db.record_transfer(&TransferHistoryRecord {
                    transfer_id: tx_id,
                    peer_id: peer_s,
                    direction: "send".into(),
                    total_bytes: 0,
                    bytes_per_sec: None,
                    item_count: 0,
                    status: "error".into(),
                    error: Some(e.to_string()),
                    completed_at_unix: now_unix(),
                });
            }
        }
        drop(db);
        #[cfg(windows)]
        notifications::show(notification.0, &notification.1);
    }
}

async fn drain_offline_queue(
    store: &Arc<Mutex<Store>>,
    candidates: &Arc<Mutex<CandidateTracker>>,
    identity: &Arc<Identity>,
) {
    let queued = store
        .lock()
        .ok()
        .and_then(|db| db.list_queued_local_sends().ok())
        .unwrap_or_default();
    if queued.is_empty() {
        return;
    }

    for (rec, raw_paths) in queued {
        let Ok(target_id) = DeviceId::parse(&rec.device_id) else {
            continue;
        };
        // Re-check trust and transfer_send permission at the point of use.
        let peer_opt = store.lock().ok().and_then(|db| {
            let peer = db.get_peer(&target_id).ok().flatten()?;
            if peer.revoked {
                return None;
            }
            let allowed = db
                .get_policy(&target_id)
                .ok()
                .is_some_and(|p| p.is_permitted(Capability::TransferSend));
            allowed.then_some(peer)
        });
        let Some(peer) = peer_opt else {
            if let Ok(db) = store.lock() {
                let _ = db.update_local_send_state(&rec.operation_id, "denied");
            }
            continue;
        };

        let paths: Vec<PathBuf> = raw_paths.into_iter().map(PathBuf::from).collect();

        // Build candidate list: live mDNS candidates first, then last authenticated endpoint.
        let mut dial_addrs: Vec<SocketAddr> = candidates
            .lock()
            .ok()
            .map(|mut t| t.candidates_for_device(target_id.as_str(), Instant::now()))
            .unwrap_or_default();
        if let Some(last) = peer.last_addr.as_deref()
            && let Ok(parsed) = last.parse::<SocketAddr>()
            && !dial_addrs.contains(&parsed)
        {
            dial_addrs.push(parsed);
        }
        if dial_addrs.is_empty() {
            continue;
        }

        let Ok(ep) = TransportEndpoint::bind("0.0.0.0:0".parse().unwrap(), identity.clone()) else {
            continue;
        };
        {
            if !store
                .lock()
                .ok()
                .and_then(|db| {
                    db.get_local_send_operation(&rec.operation_id)
                        .ok()
                        .flatten()
                })
                .is_some_and(|op| op.state == "queued")
            {
                continue;
            }
            if let Ok(conn) = ep.connect_preferred(dial_addrs, &peer.fingerprint).await {
                let addr = conn.remote_address();
                if let Ok(db) = store.lock() {
                    let _ = db.update_peer_endpoint(&target_id, &addr.to_string());
                }
                execute_local_send_job(
                    store.clone(),
                    conn.clone(),
                    rec.operation_id,
                    rec.transfer_id,
                    rec.device_id,
                    paths,
                )
                .await;
                conn.close(0u32.into(), b"done");
                ep.wait_idle().await;
            }
        }
        ep.close();
    }
}

fn send_and_print_ipc(req: IpcRequest) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        let name = connect_ipc::win_pipe::current_pipe_name();
        let resp = connect_ipc::win_pipe::send_request(&name, &req, Duration::from_secs(2))?;
        println!("{}", serde_json::to_string_pretty(&resp)?);
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = req;
        bail!("Windows named-pipe IPC is only available on Windows")
    }
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn read_yes() -> bool {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok()
        && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}
