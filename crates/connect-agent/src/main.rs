//! Standalone per-user EasyConnect agent & CLI controller.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use connect_core::{DeviceId, DeviceOs, Visibility, normalize_device_name};
use connect_identity::{Identity, InviteRegistry, PairingInvite, default_keystore};
use connect_ipc::{IPC_VERSION, IpcRequest, IpcResponse};
use connect_storage::Store;
use connect_theme::{Palette, ThemePref};
use connect_transfer::collect_sources;
use connect_transport::{TransportEndpoint, pairing, transfer_wire};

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

#[tokio::main]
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
            let ep = TransportEndpoint::bind("0.0.0.0:0".parse()?, Arc::new(identity))?;
            let (conn, _) = ep.connect(target_addr, Some(&peer.fingerprint)).await?;
            let tx_id = format!("tx-{}", std::process::id());
            transfer_wire::send_transfer(&conn, &tx_id, &items, &sources).await?;
            println!("Transfer {tx_id} completed and verified.");
            conn.close(0u32.into(), b"done");
            ep.wait_idle().await;
        }
        "listen" => {
            let bind_addr: SocketAddr = arg_value(&args, "--bind")
                .unwrap_or_else(|| "0.0.0.0:0".into())
                .parse()?;
            let inbox = PathBuf::from(
                arg_value(&args, "--inbox")
                    .unwrap_or_else(|| state_dir.join("Received").to_string_lossy().to_string()),
            );
            let (identity, store, name) = load_state(&state_dir)?;
            let dev_id = identity.device_id.to_string();
            let trusted_count = store
                .list_trusted_peers()?
                .into_iter()
                .filter(|p| !p.revoked)
                .count();
            let ep = TransportEndpoint::bind(bind_addr, Arc::new(identity))?;
            let local_addr = ep.local_addr()?;
            println!(
                "EasyConnect agent listening on {local_addr} (inbox: {})",
                inbox.display()
            );

            #[cfg(target_os = "windows")]
            let _guard = connect_ipc::win_pipe::acquire_single_instance("agent")?
                .context("another EasyConnect agent instance is already running")?;

            #[cfg(target_os = "windows")]
            {
                let pipe_name = connect_ipc::win_pipe::current_pipe_name();
                let port = local_addr.port();
                let name_c = name.clone();
                let dev_id_c = dev_id.clone();
                std::thread::Builder::new()
                    .name("easyconnect-ipc".into())
                    .spawn(move || {
                        let _ =
                            connect_ipc::win_pipe::serve_pipe(pipe_name, move |req| match req {
                                IpcRequest::Ping => IpcResponse::Pong {
                                    version: IPC_VERSION,
                                },
                                IpcRequest::Status => IpcResponse::Status {
                                    version: IPC_VERSION,
                                    device_id: dev_id_c.clone(),
                                    device_name: name_c.clone(),
                                    visibility: Visibility::Trusted,
                                    trusted_count,
                                    listening_port: Some(port),
                                },
                                IpcRequest::ListPeers => IpcResponse::Peers { peers: vec![] },
                                IpcRequest::Stop => IpcResponse::Stopping,
                            });
                    })?;
            }

            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        println!("Stopping EasyConnect agent.");
                        break;
                    }
                    incoming = ep.accept() => {
                        let Some(Ok((conn, peer_fp))) = incoming else { continue };
                        let Ok(trusted) = store.is_trusted_fingerprint(&peer_fp) else { continue };
                        if !trusted {
                            conn.close(2u32.into(), b"untrusted peer");
                            continue;
                        }
                        let inbox_c = inbox.clone();
                        tokio::spawn(async move {
                            match transfer_wire::receive_transfer(&conn, &peer_fp, &inbox_c, |offer| {
                                println!("Accepted transfer {} ({} bytes, {} items)", offer.transfer_id, offer.total_bytes, offer.items.len());
                                true
                            }).await {
                                Ok((tx, bytes, count)) => println!("Received {tx}: {bytes} bytes in {count} item(s)"),
                                Err(e) => tracing::warn!("transfer failed: {e}"),
                            }
                            let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
                        });
                    }
                }
            }
            ep.close();
        }
        "ipc-ping" => {
            #[cfg(target_os = "windows")]
            {
                let name = connect_ipc::win_pipe::current_pipe_name();
                let resp = connect_ipc::win_pipe::send_request(
                    &name,
                    &IpcRequest::Status,
                    Duration::from_secs(2),
                )?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
            }
            #[cfg(not(target_os = "windows"))]
            anyhow::bail!("Windows named-pipe IPC is only available on Windows");
        }
        _ => {
            println!("EasyConnect agent (easyconnect/1)");
            println!("Commands:");
            println!("  init --name <name>               Create DPAPI-protected local identity");
            println!("  status                           Show identity and trust status");
            println!("  devices                          List trusted/revoked peers");
            println!("  revoke <device-id>               Revoke a trusted peer");
            println!("  themes                           List EasyShell-compatible theme presets");
            println!("  pair-invite [--bind ip:port]     Generate single-use QR invite and wait");
            println!("  pair-join '<qr-json>'            Pair using scanned QR invite");
            println!("  listen [--bind ip:port] [--inbox dir]  Accept transfers & serve IPC");
            println!("  send --to ip:port --peer id --file path  Send verified file/folder");
            println!("  ipc-ping                         Query running local agent via named pipe");
            println!("Global flags:");
            println!("  --state-dir <path>               Override default state directory");
        }
    }

    Ok(())
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn read_yes() -> bool {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).is_ok()
        && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}
