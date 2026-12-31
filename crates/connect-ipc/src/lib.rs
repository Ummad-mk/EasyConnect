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
    pub transfer_id: String,
    pub peer_id: String,
    pub direction: String,
    pub total_bytes: u64,
    pub item_count: u32,
    pub status: String,
    pub error: Option<String>,
    pub completed_at_unix: i64,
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

/// Requests sent by local EasySystem clients to `connect-agent`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    Ping,
    Status,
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
    Stop,
}

/// Responses returned by `connect-agent`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcResponse {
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
