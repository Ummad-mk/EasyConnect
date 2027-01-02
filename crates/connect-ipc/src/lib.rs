//! Versioned local IPC contract for EasySystem clients (EasyShell, EasyFiles, EasyClip, Hub).
//!
//! On Windows, uses a per-user, per-session named pipe restricted via SDDL to the current
//! user SID, SYSTEM, and Administrators with `PIPE_REJECT_REMOTE_CLIENTS`. Never exposes
//! private keys or arbitrary remote commands.

use connect_core::{Capability, PeerSummary, PermissionDecision, Visibility};
use serde::{Deserialize, Serialize};

pub const IPC_VERSION: u32 = 1;
pub const MAX_IPC_MESSAGE: usize = 1 << 20;

/// Summary of a completed or failed transfer returned over local IPC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferHistoryItem {
    #[serde(default)]
    pub bytes_per_sec: Option<u64>,
    pub transfer_id: String,
    pub peer_id: String,
    pub direction: String,
    pub total_bytes: u64,
    pub item_count: u32,
    pub status: String,
    pub error: Option<String>,
    pub completed_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveReceive {
    pub id: u64,
    pub peer: String,
    pub items: usize,
    pub total: u64,
    pub received: u64,
    pub bytes_per_sec: Option<u64>,
}

/// A single capability grant returned over local IPC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionEntry {
    pub capability: Capability,
    pub decision: PermissionDecision,
}

/// Incoming remote clipboard entry exposed to EasyShell's `EasyClip` over local IPC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardItemDto {
    pub event_id: String,
    pub origin_device: String,
    pub origin_name: Option<String>,
    pub mime_type: String,
    pub text: String,
    pub received_at_unix: i64,
    pub expires_at_unix: i64,
}

/// Shared remote root described with an opaque `root_id` (CN-03).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRootDto {
    pub root_id: String,
    pub label: String,
    pub writable: bool,
    pub deletable: bool,
}

/// Remote directory entry described with opaque identifiers and cursor paging (CN-03).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntryDto {
    pub item_id: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: Option<i64>,
}

/// Status of an authorized remote file transfer (CN-04).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStateDto {
    Selected,
    Queued,
    AwaitingApproval,
    Offered,
    Accepted,
    Transferring,
    Running,
    Verifying,
    Verified,
    Completed,
    Rejected,
    Expired,
    Paused,
    Cancelled,
    Revoked,
    Failed,
}

/// UI surface eligible to claim an incoming transfer offer for consent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceOwner {
    Easyspace,
    Easyfiles,
    Hub,
}

/// Explicit user consent decision for a pending incoming transfer offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentDecision {
    Accept,
    Reject,
}

/// Pending incoming transfer offer awaiting explicit user approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingOfferDto {
    pub offer_id: String,
    pub device_id: String,
    pub peer_name: String,
    pub item_count: u32,
    pub total_bytes: u64,
    pub created_at_unix: i64,
    pub expires_at_unix: i64,
    #[serde(default)]
    pub claim_owner: Option<SurfaceOwner>,
    #[serde(default)]
    pub claim_expires_at_unix: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSendSummary {
    pub operation_id: String,
    pub transfer_id: String,
    pub device_id: String,
    pub item_count: u32,
    pub total_bytes: u64,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairStage {
    Waiting {
        code: String,
        expires: i64,
        port: u16,
    },
    Verify {
        name: String,
        comparison: String,
    },
    Confirmed,
    Finished {
        message: String,
    },
}

/// Requests sent by local EasySystem clients to `connect-agent`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    ListReceives,
    Ping,
    Status,
    StartPairing,
    PairStatus {
        session: String,
    },
    DecidePair {
        session: String,
        accept: bool,
    },
    RenameDevice {
        device_id: Option<String>,
        name: String,
    },
    ListLocalSends,
    LocalSendStatus {
        operation_id: String,
    },
    ListPeers,
    History {
        limit: usize,
    },
    Revoke {
        device_id: String,
    },
    GetPermissions {
        device_id: String,
    },
    SetPermission {
        device_id: String,
        capability: Capability,
        decision: PermissionDecision,
    },
    SetVisibility {
        visibility: Visibility,
    },
    SendClipboard {
        peer_id: String,
        addr: String,
        text: String,
        #[serde(default)]
        sensitive_hint: bool,
    },
    ListIncomingClipboard,
    ClearIncomingClipboard,
    /// Authorized remote browsing using opaque root/item IDs and cursors (CN-03).
    ListRemoteRoots {
        device_id: String,
    },
    ListRemotePage {
        device_id: String,
        root_id: String,
        #[serde(default)]
        parent_id: Option<String>,
        #[serde(default)]
        cursor: Option<String>,
        limit: u32,
    },
    StatRemoteItem {
        device_id: String,
        root_id: String,
        item_id: String,
    },
    PreviewRemoteItem {
        device_id: String,
        root_id: String,
        item_id: String,
        max_bytes: u32,
    },
    /// Authorized remote file transfers bound to peer, grant and digest (CN-04).
    OfferTransfer {
        device_id: String,
        root_id: String,
        item_id: String,
        dest_hint: String,
        expected_size: u64,
        #[serde(default)]
        expected_sha256: Option<String>,
    },
    AcceptTransfer {
        transfer_id: String,
    },
    CancelTransfer {
        transfer_id: String,
    },
    ResumeTransfer {
        transfer_id: String,
        peer_id: String,
        grant_id: String,
        expected_sha256: String,
    },
    TransferStatus {
        transfer_id: String,
    },
    /// Queue user-selected local regular files for a paired device with durable idempotency.
    SendLocalFiles {
        request_id: String,
        operation_id: String,
        device_id: String,
        paths: Vec<String>,
    },
    /// Reconcile an outgoing send job after an ambiguous timeout.
    GetTransferByOperation {
        request_id: String,
        operation_id: String,
    },
    /// List incoming transfer offers currently awaiting explicit user consent.
    ListPendingOffers {
        request_id: String,
    },
    /// Acquire a single-owner UI lease for presenting an incoming offer prompt.
    ClaimOffer {
        request_id: String,
        offer_id: String,
        owner: SurfaceOwner,
        lease_secs: u32,
    },
    /// Submit an explicit accept or reject decision for a pending incoming offer.
    DecideOffer {
        request_id: String,
        operation_id: String,
        offer_id: String,
        decision: ConsentDecision,
        #[serde(default)]
        owner: Option<SurfaceOwner>,
    },
    Stop,
}

/// Responses returned by `connect-agent`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcResponse {
    Receives { rows: Vec<LiveReceive>, generation: u64 },
    PairState {
        session: String,
        stage: PairStage,
    },
    LocalSends {
        jobs: Vec<LocalSendSummary>,
    },
    LocalSendState {
        #[serde(default)]
        link_bps: u64,
        state: String,
        sent: u64,
    },
    Pong {
        version: u32,
    },
    Status {
        version: u32,
        device_id: String,
        device_name: String,
        visibility: Visibility,
        trusted_count: usize,
        active_sessions: usize,
        pending_clipboard: usize,
        listening_port: Option<u16>,
    },
    Peers {
        peers: Vec<PeerSummary>,
    },
    History {
        items: Vec<TransferHistoryItem>,
    },
    Permissions {
        device_id: String,
        entries: Vec<PermissionEntry>,
    },
    IncomingClipboard {
        items: Vec<ClipboardItemDto>,
    },
    RemoteRoots {
        device_id: String,
        roots: Vec<RemoteRootDto>,
    },
    RemotePage {
        device_id: String,
        root_id: String,
        entries: Vec<RemoteEntryDto>,
        next_cursor: Option<String>,
    },
    RemoteStat {
        device_id: String,
        root_id: String,
        entry: RemoteEntryDto,
    },
    RemotePreview {
        device_id: String,
        root_id: String,
        item_id: String,
        mime_type: String,
        data_base64: String,
        truncated: bool,
    },
    TransferOffered {
        transfer_id: String,
    },
    TransferProgress {
        transfer_id: String,
        state: TransferStateDto,
        bytes_done: u64,
        total_bytes: u64,
        verified: bool,
        error: Option<String>,
    },
    TransferQueued {
        request_id: String,
        operation_id: String,
        transfer_id: String,
        revision: u64,
        #[serde(default)]
        deduplicated: bool,
        #[serde(default)]
        state: Option<String>,
    },
    PendingOffers {
        request_id: String,
        offers: Vec<PendingOfferDto>,
    },
    OfferClaimed {
        request_id: String,
        offer_id: String,
        claimed: bool,
        owner: SurfaceOwner,
        #[serde(default)]
        claim_expires_at_unix: Option<i64>,
    },
    OfferDecided {
        request_id: String,
        operation_id: String,
        offer_id: String,
        state: TransferStateDto,
        #[serde(default)]
        already_decided: bool,
    },
    Ok {
        message: String,
    },
    Stopping,
    Error {
        message: String,
    },
}

/// Format the per-user, per-session Windows pipe name.
pub fn pipe_name_for(user: &str, session_id: u32) -> String {
    let safe_user: String = user
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    format!(r"\\.\pipe\easyconnect-{safe_user}-{session_id}")
}

/// Format an explicit SDDL granting access only to `user_sid`, SYSTEM, and Administrators.
pub fn owner_sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;{user_sid})(A;;GA;;;SY)(A;;GA;;;BA)")
}

#[cfg(target_os = "windows")]
pub mod win_pipe {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;

    use connect_core::{ConnectError, Result};
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, HLOCAL,
        LocalFree,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_SHARE_NONE, FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
    };
    use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken, ReleaseMutex,
    };
    use windows::core::{PCWSTR, PWSTR};

    use super::{IpcRequest, IpcResponse, MAX_IPC_MESSAGE, owner_sddl, pipe_name_for};

    pub struct SingleInstanceGuard(HANDLE);

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = ReleaseMutex(self.0);
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// Acquire a per-user/session `Local\` mutex so only one agent instance owns listeners.
    pub fn acquire_single_instance(group: &str) -> Result<Option<SingleInstanceGuard>> {
        let name = format!(r"Local\easyconnect-{group}-{}", current_session_id());
        let w = to_wide(&name);
        let handle = unsafe { CreateMutexW(None, true, PCWSTR(w.as_ptr())) }
            .map_err(|e| ConnectError::Ipc(format!("CreateMutexW: {e}")))?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Ok(None);
        }
        Ok(Some(SingleInstanceGuard(handle)))
    }

    pub fn current_pipe_name() -> String {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        pipe_name_for(&user, current_session_id())
    }

    pub fn current_session_id() -> u32 {
        let mut sid = 0u32;
        if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) }.is_ok() {
            sid
        } else {
            0
        }
    }

    /// Return the SID string of the current process token user.
    pub fn current_user_sid() -> Option<String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
            let mut len = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
            if len == 0 {
                let _ = CloseHandle(token);
                return None;
            }
            let mut buf = vec![0u8; len as usize];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                len,
                &mut len,
            );
            let _ = CloseHandle(token);
            ok.ok()?;
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut str_sid = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut str_sid).ok()?;
            let mut chars = 0usize;
            while *str_sid.0.add(chars) != 0 {
                chars += 1;
            }
            let out = String::from_utf16_lossy(std::slice::from_raw_parts(str_sid.0, chars));
            let _ = LocalFree(Some(HLOCAL(str_sid.0.cast())));
            Some(out)
        }
    }

    /// Serve a single-request/response loop on the named pipe until `handler` returns `Stopping`.
    pub fn serve_pipe<F>(name: String, handler: F) -> Result<()>
    where
        F: Fn(IpcRequest) -> IpcResponse + Send + 'static,
    {
        let sid = current_user_sid()
            .ok_or_else(|| ConnectError::Ipc("could not resolve current user SID".into()))?;
        let sddl = to_wide(&owner_sddl(&sid));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .map_err(|e| ConnectError::Ipc(format!("build pipe SDDL: {e}")))?;
        }
        let sd_addr = sd.0 as usize;
        let wname = to_wide(&name);

        let mut stop_after = false;
        while !stop_after {
            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd_addr as *mut _,
                bInheritHandle: false.into(),
            };
            let pipe = unsafe {
                CreateNamedPipeW(
                    PCWSTR(wname.as_ptr()),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    64 << 10,
                    64 << 10,
                    0,
                    Some(&attrs),
                )
            };
            if pipe.is_invalid() {
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(sd_addr as *mut _)));
                }
                return Err(ConnectError::Ipc("CreateNamedPipeW failed".into()));
            }
            let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok()
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                if let Ok(req_bytes) = read_bounded_msg(pipe) {
                    let resp = match serde_json::from_slice::<IpcRequest>(&req_bytes) {
                        Ok(req) => handler(req),
                        Err(e) => IpcResponse::Error {
                            message: format!("invalid request: {e}"),
                        },
                    };
                    stop_after = matches!(resp, IpcResponse::Stopping);
                    if let Ok(out) = serde_json::to_vec(&resp) {
                        let _ = write_bounded_msg(pipe, &out);
                    }
                    unsafe {
                        let _ = FlushFileBuffers(pipe);
                    }
                }
                unsafe {
                    let _ = DisconnectNamedPipe(pipe);
                }
            }
            unsafe {
                let _ = CloseHandle(pipe);
            }
        }
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sd_addr as *mut _)));
        }
        Ok(())
    }

    /// Send a single request to the named pipe and read its response.
    pub fn send_request(name: &str, req: &IpcRequest, timeout: Duration) -> Result<IpcResponse> {
        let wname = to_wide(name);
        let ms = timeout.as_millis().clamp(50, 30_000) as u32;
        let _ = unsafe { WaitNamedPipeW(PCWSTR(wname.as_ptr()), ms) };
        let pipe = unsafe {
            CreateFileW(
                PCWSTR(wname.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map_err(|e| ConnectError::Ipc(format!("connect pipe {name}: {e}")))?;
        let payload = serde_json::to_vec(req)
            .map_err(|e| ConnectError::Ipc(format!("serialize request: {e}")))?;
        let res = (|| {
            write_bounded_msg(pipe, &payload)?;
            let resp_bytes = read_bounded_msg(pipe)?;
            serde_json::from_slice::<IpcResponse>(&resp_bytes)
                .map_err(|e| ConnectError::Ipc(format!("deserialize response: {e}")))
        })();
        unsafe {
            let _ = CloseHandle(pipe);
        }
        res
    }

    fn write_bounded_msg(pipe: HANDLE, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_IPC_MESSAGE {
            return Err(ConnectError::FrameTooLarge {
                size: bytes.len(),
                max: MAX_IPC_MESSAGE,
            });
        }
        let len = (bytes.len() as u32).to_be_bytes();
        write_all(pipe, &len)?;
        write_all(pipe, bytes)
    }

    fn read_bounded_msg(pipe: HANDLE) -> Result<Vec<u8>> {
        let mut hdr = [0u8; 4];
        read_exact(pipe, &mut hdr)?;
        let len = u32::from_be_bytes(hdr) as usize;
        if len == 0 || len > MAX_IPC_MESSAGE {
            return Err(ConnectError::FrameTooLarge {
                size: len,
                max: MAX_IPC_MESSAGE,
            });
        }
        let mut buf = vec![0u8; len];
        read_exact(pipe, &mut buf)?;
        Ok(buf)
    }

    fn write_all(pipe: HANDLE, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            let mut wrote = 0u32;
            unsafe { WriteFile(pipe, Some(data), Some(&mut wrote), None) }
                .map_err(|e| ConnectError::Ipc(format!("WriteFile: {e}")))?;
            data = &data[wrote as usize..];
        }
        Ok(())
    }

    fn read_exact(pipe: HANDLE, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let mut read = 0u32;
            unsafe { ReadFile(pipe, Some(buf), Some(&mut read), None) }
                .map_err(|e| ConnectError::Ipc(format!("ReadFile: {e}")))?;
            if read == 0 {
                return Err(ConnectError::Ipc("pipe closed unexpectedly".into()));
            }
            buf = &mut buf[read as usize..];
        }
        Ok(())
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_name_and_sddl_formatting() {
        assert_eq!(
            pipe_name_for("Alice.Dev", 2),
            r"\\.\pipe\easyconnect-alicedev-2"
        );
        assert_eq!(
            owner_sddl("S-1-5-21-123"),
            "D:P(A;;GA;;;S-1-5-21-123)(A;;GA;;;SY)(A;;GA;;;BA)"
        );
    }

    #[test]
    fn ipc_extended_messages_round_trip() {
        let req = IpcRequest::SetPermission {
            device_id: "0123456789abcdef0123".into(),
            capability: Capability::ClipboardReceive,
            decision: PermissionDecision::Allow,
        };
        let json = serde_json::to_string(&req).unwrap();
        let parsed: IpcRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, req);

        let vis = IpcRequest::SetVisibility {
            visibility: Visibility::Off,
        };
        let parsed_vis: IpcRequest =
            serde_json::from_str(&serde_json::to_string(&vis).unwrap()).unwrap();
        assert_eq!(parsed_vis, vis);

        let send_clip = IpcRequest::SendClipboard {
            peer_id: "0123456789abcdef0123".into(),
            addr: "192.168.1.25:44551".into(),
            text: "hello EasyClip".into(),
            sensitive_hint: false,
        };
        let parsed_clip: IpcRequest =
            serde_json::from_str(&serde_json::to_string(&send_clip).unwrap()).unwrap();
        assert_eq!(parsed_clip, send_clip);

        let clip_resp = IpcResponse::IncomingClipboard {
            items: vec![ClipboardItemDto {
                event_id: "abc".into(),
                origin_device: "0123456789abcdef0123".into(),
                origin_name: Some("Phone".into()),
                mime_type: "text/plain;charset=utf-8".into(),
                text: "copied on phone".into(),
                received_at_unix: 100,
                expires_at_unix: 400,
            }],
        };
        let parsed_resp: IpcResponse =
            serde_json::from_str(&serde_json::to_string(&clip_resp).unwrap()).unwrap();
        assert_eq!(parsed_resp, clip_resp);

        let browse = IpcRequest::ListRemotePage {
            device_id: "0123456789abcdef0123".into(),
            root_id: "root-opaque-1".into(),
            parent_id: None,
            cursor: Some("cur-1".into()),
            limit: 50,
        };
        let parsed_browse: IpcRequest =
            serde_json::from_str(&serde_json::to_string(&browse).unwrap()).unwrap();
        assert_eq!(parsed_browse, browse);

        let offer = IpcRequest::OfferTransfer {
            device_id: "0123456789abcdef0123".into(),
            root_id: "root-opaque-1".into(),
            item_id: "item-opaque-7".into(),
            dest_hint: "report.pdf".into(),
            expected_size: 4096,
            expected_sha256: Some("aa".repeat(32)),
        };
        let parsed_offer: IpcRequest =
            serde_json::from_str(&serde_json::to_string(&offer).unwrap()).unwrap();
        assert_eq!(parsed_offer, offer);

        let prog = IpcResponse::TransferProgress {
            transfer_id: "tx-1".into(),
            state: TransferStateDto::Verified,
            bytes_done: 4096,
            total_bytes: 4096,
            verified: true,
            error: None,
        };
        let parsed_prog: IpcResponse =
            serde_json::from_str(&serde_json::to_string(&prog).unwrap()).unwrap();
        assert_eq!(parsed_prog, prog);

        let send_local = IpcRequest::SendLocalFiles {
            request_id: "req-17".into(),
            operation_id: "op-63".into(),
            device_id: "0123456789abcdef0123".into(),
            paths: vec![r"C:\Users\Example\Documents\Report.pdf".into()],
        };
        let parsed_local: IpcRequest =
            serde_json::from_str(&serde_json::to_string(&send_local).unwrap()).unwrap();
        assert_eq!(parsed_local, send_local);

        let decide = IpcRequest::DecideOffer {
            request_id: "req-24".into(),
            operation_id: "op-dec-1".into(),
            offer_id: "off-42".into(),
            decision: ConsentDecision::Reject,
            owner: Some(SurfaceOwner::Easyspace),
        };
        let parsed_decide: IpcRequest =
            serde_json::from_str(&serde_json::to_string(&decide).unwrap()).unwrap();
        assert_eq!(parsed_decide, decide);

        let queued = IpcResponse::TransferQueued {
            request_id: "req-17".into(),
            operation_id: "op-63".into(),
            transfer_id: "tx-91".into(),
            revision: 1,
            deduplicated: false,
            state: None,
        };
        let parsed_queued: IpcResponse =
            serde_json::from_str(&serde_json::to_string(&queued).unwrap()).unwrap();
        assert_eq!(parsed_queued, queued);
        let mut receipt = serde_json::to_value(&queued).unwrap();
        receipt.as_object_mut().unwrap().remove("state");
        assert_eq!(serde_json::from_value::<IpcResponse>(receipt.clone()).unwrap(), queued);
        receipt["state"] = serde_json::json!("completed");
        assert!(matches!(
            serde_json::from_value::<IpcResponse>(receipt).unwrap(),
            IpcResponse::TransferQueued { state: Some(state), .. } if state == "completed"
        ));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn named_pipe_loopback_ping() {
        use std::time::Duration;
        let name = format!(r"\\.\pipe\easyconnect-test-{}", std::process::id());
        let server_name = name.clone();
        let handle = std::thread::spawn(move || {
            win_pipe::serve_pipe(server_name, |req| match req {
                IpcRequest::Ping => IpcResponse::Stopping,
                _ => IpcResponse::Error {
                    message: "unexpected".into(),
                },
            })
        });
        std::thread::sleep(Duration::from_millis(80));
        let resp =
            win_pipe::send_request(&name, &IpcRequest::Ping, Duration::from_secs(2)).unwrap();
        assert_eq!(resp, IpcResponse::Stopping);
        handle.join().unwrap().unwrap();
    }
}
