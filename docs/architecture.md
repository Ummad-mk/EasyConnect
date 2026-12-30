# EasyConnect Architecture

EasyConnect uses a resilient, separate-process architecture so networking never blocks or crashes `EasyShell` or other EasySystem UI applications.

## Process Topology

```text
  EasyShell / EasyFiles / EasyClip / EasyPocket / Hub / CLI / UI
                               │
         Per-user, per-session Windows Named Pipe
         \\.\pipe\easyconnect-<user>-<session>
         SDDL: D:P(A;;GA;;;<USER_SID>)(A;;GA;;;SY)(A;;GA;;;BA)
         PIPE_REJECT_REMOTE_CLIENTS | bounded frames
                               ▼
                 connect-agent (per-user process)
        ┌─────────────────────────────────────────────┐
        │ connect-identity   X.509 + DPAPI + Pairing  │
        │ connect-core       FSM + Policy + Errors    │
        │ connect-protocol   easyconnect/1 framing    │
        │ connect-transfer   Staging + BLAKE3 + Path  │
        │ connect-storage    SQLite (bundled)         │
        │ connect-transport  mDNS + QUIC / mTLS 1.3   │
        └──────────────────────┬──────────────────────┘
                               │
              Direct P2P over LAN (no internet required)
              mDNS: _easyconnect._udp.local.
              QUIC / TLS 1.3: ALPN easyconnect/1
                               ▼
              Trusted EasyConnect Peer / Mobile
```

## Design Rules

1. **No developer-operated backend:** Peers bind a local UDP port to accept authenticated LAN connections. There is no account server, relay, telemetry, or cloud storage.
2. **Independent failure domains:** `connect-agent` runs unprivileged in the current user's session. If `EasyShell` closes, crashes, or restarts for sleep/wake (Safe Wake), `EasyConnect` continues independently.
3. **Single per-user instance:** Enforced via a `Local\` named mutex scoped to user and session.
4. **Bounded resources:** Finite frame limits before allocation, bounded transfer buffers, capped concurrent streams/offers, and exponential backoff with jitter on disconnect.
5. **Standalone theme system:** `connect-theme` ports EasyShell's palette tokens (`Light`, `Dark`, `Black`, `Translucent`, `Acrylic`, `Emperor`, `EmperorDark`) and backdrop enums (`Mica`, `MicaAlt`, `Acrylic`, `Glass`, `LiquidGlass`, `Solid`) without introducing a runtime dependency on `EasyShell`.
6. **Future Android bridge:** `connect-core`, `connect-protocol`, `connect-identity` (behind the `KeyStore` trait), `connect-storage`, `connect-transfer`, and `connect-transport` are platform-agnostic Rust crates ready for a thin UniFFI/JNI Kotlin wrapper once the Android companion starts.
