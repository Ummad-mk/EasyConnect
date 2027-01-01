# EasyConnect

**Your devices. Your data. Your control.**

EasyConnect is a local-first, server-free cross-OS device continuity application in the **EasySystem** ecosystem. It brings secure pairing, encrypted file sharing (`EasyDrop`), universal clipboard foundations, device status, and local ecosystem IPC to Windows (and later Android, Linux, macOS, and iOS) — without accounts, cloud relays, telemetry, or EasySystem-operated backend servers.

## Status

Active early implementation — **Phase 0–2 Rust foundation & Windows per-user agent**:

| Crate | Purpose |
|---|---|
| `connect-core` | Domain types (`DeviceId`, capabilities, permissions), connection FSM, typed errors |
| `connect-protocol` | Versioned wire protocol (`easyconnect/1`), bounded length-prefixed JSON framing |
| `connect-identity` | Local X.509 identity, Windows DPAPI keystore, trust metadata, QR/nonce pairing invites |
| `connect-storage` | Bundled SQLite store for settings, trusted peers, capability grants, transfer journal & history |
| `connect-transport` | Mutual TLS 1.3 over QUIC (`quinn` + `rustls`), RFC 5705 pairing code, mDNS discovery, session coordinator |
| `connect-transfer` | `EasyDrop` safe path validation, disk-space checks, chunked streaming, `.ecpart` staging, BLAKE3 verification, resume |
| `connect-theme` | EasySystem theme tokens & backdrop specs ported from EasyShell (standalone, zero runtime dependency on EasyShell) |
| `connect-ipc` | Per-user/session Windows named-pipe IPC with explicit SDDL ACLs and single-instance lock |
| `connect-agent` | Standalone per-user Windows agent & CLI (`init`, `status`, `pair`, `listen`, `send`, `devices`, `revoke`, `themes`, `stop`) |
| `connect-mobile` | Thin Rust JNI bridge (`cdylib`) exposing EasyConnect's shared core to Android (`arm64-v8a`) |
| `connect-testkit` | Loopback multi-peer integration tests covering pairing, rejection, revocation, transfer, resume, and path safety |

> **Android companion:** Located in `android/` (Kotlin + Jetpack Compose + Material 3, Share Sheet `ACTION_SEND`, SAF file picker, `WifiManager.MulticastLock`, mTLS 1.3 pairing & transfers). Build with `cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build -p connect-mobile --release` followed by `gradle assembleDebug` in `android/`. Physical Windows ↔ Android hardware verification is still pending.

## Architecture Highlights

- **Zero backend:** Direct peer-to-peer LAN communication via mDNS (`_easyconnect._udp.local.`) and mutual TLS 1.3 over QUIC (ALPN `easyconnect/1`).
- **OS-protected keys:** Private keys are sealed with Windows DPAPI (current-user scope) — no plaintext private-key file on Windows.
- **Verified pairing:** Short-lived, single-use QR invite (nonce + expiry + endpoint + fingerprint) bound to the TLS 1.3 RFC 5705 exporter code; both sides must confirm.
- **Default-deny permissions:** Sensitive capabilities (clipboard, notifications, remote files, remote input, remote actions) start denied per peer.
- **Resilient & independent:** Per-user process with no admin requirement. Works completely independently of `EasyShell`.

## Quick Start (Windows / Rust 1.100+)

```powershell
# Build & test everything
cargo test --workspace
cargo build --workspace

# Initialize local identity (DPAPI-protected)
cargo run -p connect-agent -- init --name "MyPC"

# Show status & available EasyShell-compatible themes
cargo run -p connect-agent -- status
cargo run -p connect-agent -- themes
```

## Documentation

- [Architecture](docs/architecture.md)
- [Protocol (`easyconnect/1`)](docs/protocol.md)
- [EasyClip Integration Contract](docs/easyclip-integration.md)
- [Threat Model](docs/threat-model.md)
- [Permissions](docs/permissions.md)
- [Compatibility](docs/compatibility.md)
- [Test Matrix](docs/test-matrix.md)
- [Security Policy](SECURITY.md)

## License

Licensed under the **GNU Affero General Public License v3.0 or later** (`AGPL-3.0-or-later`). See [LICENSE](LICENSE) for full terms.
