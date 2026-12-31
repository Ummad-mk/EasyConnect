# EasyClip Integration Contract

EasyConnect does **not** replace or ship a competing Windows clipboard UI. Instead, **EasyShell's `EasyClip`** remains the single Windows clipboard listener and popup UI, and automatically unlocks cross-device sync whenever `easyconnect-agent` is running on the same user session.

> **Status:** EasyConnect's side (IPC commands, unified QUIC dispatcher, permission enforcement, BLAKE3 verification, TTL, and echo-loop deduplication) is implemented. **No edits have been made to `EasyShell` yet.**

## Pipe & Framing

- **Pipe name:** `\\.\pipe\easyconnect-<lowercase-user>-<session_id>`
- **Security:** SDDL `D:P(A;;GA;;;<USER_SID>)(A;;GA;;;SY)(A;;GA;;;BA)`, `PIPE_REJECT_REMOTE_CLIENTS`
- **Framing:** `u32` big-endian length prefix (max `1 MiB`) + UTF-8 JSON body (`IpcRequest` → `IpcResponse`)
- **Graceful absence:** If the pipe does not exist or times out, `EasyClip` must silently run in local-only mode with zero errors or UI stalls.

## Requests Used by EasyClip

### 1. Check agent status & pending count
```json
{ "cmd": "status" }
```
Response:
```json
{
  "kind": "status",
  "version": 1,
  "device_id": "265615c6e644decdf4ac",
  "device_name": "MyPC",
  "visibility": "trusted",
  "trusted_count": 1,
  "active_sessions": 0,
  "pending_clipboard": 2,
  "listening_port": 44561
}
```

### 2. List trusted peers for "Send to device"
```json
{ "cmd": "list_peers" }
```

### 3. Send a clipboard text item to a paired peer
```json
{
  "cmd": "send_clipboard",
  "peer_id": "265615c6e644decdf4ac",
  "addr": "192.168.1.25:44561",
  "text": "Copied text from EasyClip",
  "sensitive_hint": false
}
```
> Always pass `sensitive_hint: true` (or skip calling IPC) when `EasyClip`'s password-manager / secret filter matches. `connect-agent` also rejects `sensitive_hint: true` and payloads over `1 MiB`.

### 4. Fetch pending remote clipboard items
```json
{ "cmd": "list_incoming_clipboard" }
```
Response:
```json
{
  "kind": "incoming_clipboard",
  "items": [
    {
      "event_id": "9f8e7d6c5b4a...",
      "origin_device": "c12dadf250fb532e1c62",
      "origin_name": "Galaxy",
      "mime_type": "text/plain;charset=utf-8",
      "text": "Copied on phone",
      "received_at_unix": 1798648489,
      "expires_at_unix": 1798648789
    }
  ]
}
```

### 5. Clear pending incoming items
```json
{ "cmd": "clear_incoming_clipboard" }
```

## Echo-Loop & Privacy Rules for EasyClip

1. **Never silently overwrite the live Windows clipboard** when polling `list_incoming_clipboard`. Insert incoming entries into `EasyClip`'s list with their `origin_name` badge so the user explicitly clicks to copy/paste.
2. **Track seen `event_id` values** on the `EasyClip` side as well, so pasting a remote item does not immediately re-send it back to the sender when auto-sync is enabled.
3. **Never touch `EasyShell`'s UI thread** for named-pipe calls — run all IPC requests on a background worker thread with short timeouts.
4. **Permissions remain default-deny:** Incoming clipboard items are accepted only after the user grants `clipboard_receive` (`prompt` or `allow`) for that specific peer.
