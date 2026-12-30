# Platform Compatibility Matrix

Legend: **Implemented** = built and unit/loopback-tested in this repo; **Planned** = target using public APIs; **Research** = feasibility prototype required.

| Capability | Windows ↔ Windows | Windows ↔ Android | Windows ↔ iOS | Notes |
|---|---|---|---|---|
| Local identity + OS keystore | Implemented (DPAPI) | Planned (Android Keystore) | Planned (Keychain) | No plaintext key file on Windows |
| mDNS discovery + manual endpoint | Implemented | Planned (NSD / `mdns-sd`) | Planned (Network framework) | Guest Wi-Fi isolation may block mDNS |
| QR invite + mTLS 1.3 pairing | Implemented (core + CLI) | Planned | Planned | Requires camera scan UI on mobile |
| EasyDrop file/folder transfer | Implemented (core + loopback) | Planned (SAF URIs) | Planned | Resume + BLAKE3 + safe paths |
| Local named-pipe IPC | Implemented (Windows) | N/A | N/A | Per-user/session SDDL ACLs |
| EasyShell theme tokens | Implemented (`connect-theme`) | Planned (Compose tokens) | Planned | Zero runtime dep on EasyShell |
| Clipboard sync | Planned (Phase 3) | Planned (manual/share first) | Planned (PasteControl) | Android 10+ restricts background reads |
| Device status / battery / ring | Planned (Phase 3) | Planned | Planned | Opt-in per peer |
| Screen / camera / display | Research (Phase 6) | Research (Phase 6) | Research (Phase 6) | Separate threat model & consent |

## Unverified Physical Scenarios

No claim is made for physical LAN/Wi-Fi throughput, hotspot behavior, Android background lifecycle, or Windows sleep/wake gates until executed on target hardware and logged in [test-matrix.md](test-matrix.md).
