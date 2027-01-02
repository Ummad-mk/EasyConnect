//! Non-blocking named-pipe client adapter talking to `easyconnect-agent`.
//! Every call runs off the GPUI UI thread; frequent progress reads are limited to active jobs.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use connect_core::{Capability, Visibility};
use connect_ipc::{ConsentDecision, IpcRequest, IpcResponse, SurfaceOwner};

use crate::model::AgentSnapshot;

const TIMEOUT: Duration = Duration::from_millis(800);

pub(crate) fn request(req: &IpcRequest) -> Result<IpcResponse, String> {
    #[cfg(target_os = "windows")]
    {
        let pipe = connect_ipc::win_pipe::current_pipe_name();
        connect_ipc::win_pipe::send_request(&pipe, req, TIMEOUT).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = req;
        Err("Windows named pipe unavailable on this platform".into())
    }
}

pub fn req_id(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{nanos}")
}

// The listener recreates the pipe after each request. Retry only idempotent reads.
pub(crate) fn snapshot_read(req: &IpcRequest) -> Result<IpcResponse, String> {
    let mut result = request(req);
    for delay in [15, 50] {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(delay));
        result = request(req);
    }
    result
}

pub fn fetch_snapshot() -> AgentSnapshot {
    let Ok(IpcResponse::Status {
        device_id,
        device_name,
        trusted_count,
        active_sessions,
        listening_port,
        ..
    }) = snapshot_read(&IpcRequest::Status)
    else {
        return AgentSnapshot::default();
    };
    let peers = match snapshot_read(&IpcRequest::ListPeers) {
        Ok(IpcResponse::Peers { peers }) => peers.into_iter().filter(|p| p.trusted).collect(),
        _ => Vec::new(),
    };
    let mut easyclip = std::collections::HashSet::new();
    let receive = peers
        .iter()
        .filter(|p| p.trusted)
        .filter_map(|peer| {
            let device_id = peer.id.to_string();
            let IpcResponse::Permissions { entries, .. } =
                snapshot_read(&IpcRequest::GetPermissions {
                    device_id: device_id.clone(),
                })
                .ok()?
            else {
                return None;
            };
            if entries.iter().any(|e| {
                e.capability == Capability::ClipboardReceive
                    && e.decision == connect_core::PermissionDecision::Allow
            }) {
                easyclip.insert(device_id.clone());
            }
            let value = entries
                .iter()
                .find(|e| e.capability == Capability::TransferReceive)?;
            Some((device_id, value.decision))
        })
        .collect();
    let history = match snapshot_read(&IpcRequest::History { limit: 40 }) {
        Ok(IpcResponse::History { items }) => items,
        _ => Vec::new(),
    };
    let pending_offers = match snapshot_read(&IpcRequest::ListPendingOffers {
        request_id: req_id("offers"),
    }) {
        Ok(IpcResponse::PendingOffers { offers, .. }) => offers,
        _ => Vec::new(),
    };
    AgentSnapshot {
        online: true,
        device_id,
        device_name,
        trusted_count,
        active_sessions,
        listening_port,
        peers,
        receive,
        easyclip,
        local_jobs: match snapshot_read(&IpcRequest::ListLocalSends) {
            Ok(IpcResponse::LocalSends { jobs }) => jobs,
            _ => Vec::new(),
        },
        history,
        pending_offers,
    }
}

pub fn send_local_files(device_id: String, paths: Vec<String>) -> Result<IpcResponse, String> {
    request(&IpcRequest::SendLocalFiles {
        request_id: req_id("req"),
        operation_id: req_id("op"),
        device_id,
        paths,
    })
}

pub fn decide_offer(offer_id: String, accept: bool) -> Result<IpcResponse, String> {
    let decision = if accept {
        ConsentDecision::Accept
    } else {
        ConsentDecision::Reject
    };
    let _ = request(&IpcRequest::ClaimOffer {
        request_id: req_id("claim"),
        offer_id: offer_id.clone(),
        owner: SurfaceOwner::Hub,
        lease_secs: 60,
    });
    request(&IpcRequest::DecideOffer {
        request_id: req_id("dec"),
        operation_id: req_id("op"),
        offer_id,
        decision,
        owner: Some(SurfaceOwner::Hub),
    })
}

pub fn revoke_peer(device_id: String) -> Result<IpcResponse, String> {
    request(&IpcRequest::Revoke { device_id })
}

pub fn set_visibility(visibility: Visibility) -> Result<IpcResponse, String> {
    request(&IpcRequest::SetVisibility { visibility })
}

pub fn cancel_transfer(transfer_id: String) -> Result<IpcResponse, String> {
    request(&IpcRequest::CancelTransfer { transfer_id })
}

/// Spawn sibling `easyconnect-agent.exe listen` detached when the user clicks Start Agent.
pub fn spawn_agent_listener(hidden: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("missing executable parent")?;
    #[cfg(target_os = "windows")]
    let agent = dir.join("easyconnect-agent.exe");
    #[cfg(not(target_os = "windows"))]
    let agent = dir.join("easyconnect-agent");
    if !agent.is_file() {
        return Err(format!(
            "Agent binary not found next to UI: {}",
            agent.display()
        ));
    }
    let mut cmd = std::process::Command::new(agent);
    cmd.args(["listen", "--bind", "0.0.0.0:44550"]);
    if hidden {
        cmd.args(["--visibility", "off"]);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start agent: {e}"))
}
