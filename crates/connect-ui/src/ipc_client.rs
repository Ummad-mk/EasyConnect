//! Non-blocking named-pipe client adapter talking to `easyconnect-agent`.
//! Every call runs off the GPUI UI thread; never polls while idle.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use connect_core::{Capability, PermissionDecision, Visibility};
use connect_ipc::{ConsentDecision, IpcRequest, IpcResponse, SurfaceOwner};

use crate::model::AgentSnapshot;

const TIMEOUT: Duration = Duration::from_millis(800);

fn request(req: &IpcRequest) -> Result<IpcResponse, String> {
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

pub fn fetch_snapshot() -> AgentSnapshot {
    let Ok(IpcResponse::Status {
        device_id,
        device_name,
        trusted_count,
        active_sessions,
        listening_port,
        ..
    }) = request(&IpcRequest::Status)
    else {
        return AgentSnapshot::default();
    };
    let peers = match request(&IpcRequest::ListPeers) {
        Ok(IpcResponse::Peers { peers }) => peers,
        _ => Vec::new(),
    };
    let history = match request(&IpcRequest::History { limit: 40 }) {
        Ok(IpcResponse::History { items }) => items,
        _ => Vec::new(),
    };
    let pending_offers = match request(&IpcRequest::ListPendingOffers {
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

pub fn set_receive_permission(device_id: String, allow: bool) -> Result<IpcResponse, String> {
    request(&IpcRequest::SetPermission {
        device_id,
        capability: Capability::TransferReceive,
        decision: if allow {
            PermissionDecision::Allow
        } else {
            PermissionDecision::Prompt
        },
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
pub fn spawn_agent_listener() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("missing executable parent")?;
    #[cfg(target_os = "windows")]
    let agent = dir.join("easyconnect-agent.exe");
    #[cfg(not(target_os = "windows"))]
    let agent = dir.join("easyconnect-agent");
    if !agent.is_file() {
        return Err(format!("Agent binary not found next to UI: {}", agent.display()));
    }
    let mut cmd = std::process::Command::new(agent);
    cmd.args(["listen", "--bind", "0.0.0.0:44550"]);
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
