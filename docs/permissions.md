# EasyConnect Permissions Model

Every sensitive capability is **default-deny** per trusted peer. Pairing alone never silently grants full access.

| Capability | Default after pairing | Allowed policies |
|---|---|---|
| `transfer_receive` | `Prompt` | `Deny`, `Prompt`, `Allow` |
| `transfer_send` | `Allow` | `Deny`, `Prompt`, `Allow` |
| `clipboard_receive` | `Deny` | `Deny`, `Prompt`, `Allow` |
| `clipboard_send` | `Deny` | `Deny`, `Prompt`, `Allow` |
| `device_status` | `Deny` | `Deny`, `Prompt`, `Allow` |
| `ring_device` | `Deny` | `Deny`, `Prompt`, `Allow` |
| `notifications` | `Deny` | `Deny`, `Prompt`, `Allow` |
| `remote_files_read` | `Deny` | `Deny`, `Prompt`, `Allow` |
| `remote_files_write` | `Deny` | `Deny`, `Prompt`, `Allow` |
| `remote_input` | `Deny` | `Deny`, `Prompt`, `Allow` |
| `remote_actions` | `Deny` | `Deny`, `Prompt`, `Allow` |

## Rules

- Unpairing revokes all grants immediately and terminates active sessions.
- Capability negotiation during `Hello` / `HelloAck` declares **support**, never **authorization**.
- Every incoming operation checks `(peer_trusted && grant(capability) != Deny)` before executing.
