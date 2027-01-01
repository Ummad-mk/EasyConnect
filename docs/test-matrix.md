# EasyConnect Test Matrix

## Automated Tests (CI / Local Cargo)

| Area | Coverage |
|---|---|
| `connect-core` | DeviceId validation, permission default-deny policy, connection FSM transitions, backoff bounds |
| `connect-protocol` | Frame round-trip, oversized frame rejection before allocation, untrusted hello cap, version mismatch |
| `connect-identity` | Identity persistence, Windows DPAPI seal/unseal round-trip, QR invite serialize/parse, expiry & replay rejection |
| `connect-storage` | SQLite schema init, trust CRUD, permission grant updates, revocation, transfer journal persistence & resume lookup |
| `connect-transfer` | Relative path validator (traversal, UNC, drive letter, reserved names, ADS, control chars, case collisions), `.ecpart` staging, BLAKE3 verification, collision numbering |
| `connect-theme` | All EasyShell theme presets resolve valid palettes, opacity clamping, dark/light flags |
| `connect-ipc` | Pipe name scoping by user/session, SDDL generation, request/response loopback |
| `connect-testkit` | End-to-end two-peer QUIC/mTLS 1.3 loopback: valid QR pairing, wrong fingerprint rejection, replayed/expired invite rejection, mid-session revocation, bidirectional file transfer, zero-byte file, corrupt hash rejection, resume from partial `.ecpart` |

## Physical Hardware Tests (Owner Verification Required)

| Scenario | Expected Result | Status |
|---|---|---|
| Two Windows PCs on home Wi-Fi (no internet) | Pair, reconnect, transfer verified files | Pending hardware |
| Guest Wi-Fi / multicast blocked | Manual endpoint fallback or clear error | Pending hardware |
| Sleep/wake (1, 5, 20, 30, 60 min) | No duplicate instances, no EasyShell freeze, clean reconnect | Pending hardware |
| Multi-GB file (>4 GB) | Bounded RAM, resumable, verified BLAKE3 | Pending hardware |
| Windows ↔ Android pairing (SM-A556E) | mTLS 1.3 pairing + 6-digit code | Verified (`2027-01-01`) |
| Android → Windows 2.4 GHz `12.85 MB` MP4 (Cubic, `256 KiB`) | Baseline | `3,059 ms`, first byte `14 ms`, `4.20 MB/s` |
| Android → Windows 2.4 GHz `12.85 MB` MP4 (BBR rx, `256 KiB`) | Channel 6, `144.4 Mbps` PHY | `1,948 ms`, first byte `10 ms`, `6.60 MB/s` |
| Android → Windows 5 GHz `12.85 MB` MP4 (BBR, `1 MiB`) | Ch 149, `866.7 Mbps` PHY | `646 ms`, first byte `12 ms`, `19.9 MB/s` |
| Android → Windows 5 GHz `12.85 MB` MP4 (pipelined + zero-copy FD) | Ch 149, `866.7 Mbps` PHY | `705 ms`, first byte `26 ms`, `18.2 MB/s` |
| Android → Windows 5 GHz `60.86 MB` (pipelined + zero-copy FD) | Ch 149, `866.7 Mbps` PHY | **`1,463 ms`, first byte `27 ms`, `41.6 MB/s` (`332.8 Mbps`)** |
| Android → Windows 5 GHz `169.00 MB` (`20270101_201407.mp4`, `v0.1.0-41mbps`) | Phone hotspot (direct 5 GHz Ch 149, 802.11ac, RX `650` / TX `866.7 Mbps` PHY, `83%` signal) | `49 MB/s` (`~392 Mbps`) (owner-reported; `169,001,959 B` confirmed on disk) |
| Android → Windows 5 GHz `169.00 MB` (`20270101_201407 (2).mp4`, `exp/speed-3x`) | Phone hotspot (direct 5 GHz Ch 149, 802.11ac, RX `650` / TX `866.7 Mbps` PHY, `83%` signal), inline BLAKE3 + pool | **`63.9 MB/s` (`~511.2 Mbps`, `78.6%` of RX PHY)** — **+30.4% (1.30×)** vs `v0.1.0-41mbps` (`169,001,959 B` on disk) |
| Android → Windows 5 GHz `260.79 MB` (`My_movie_48 (2).mp4`, `exp/speed-3x`) | Phone hotspot (direct 5 GHz Ch 149, 802.11ac, RX `650` / TX `866.7 Mbps` PHY, `83%` signal), inline BLAKE3 + pool | **`67 MB/s` (`~536 Mbps`, `82.5%` of RX PHY)** (`260,793,827 B` on disk) |
| Android → Windows 5 GHz batch (`ACTION_SEND_MULTIPLE` / repeated large sends, `exp/speed-3x`) | Phone hotspot (direct 5 GHz Ch 149, 802.11ac, RX `650` / TX `866.7 Mbps` PHY, `83%` signal), inline BLAKE3 + pool | **`60–65 MB/s` (`~480–520 Mbps`, `74–80%` of RX PHY)** sustained (`0` leftover `.ecpart` files) |
| Android → Windows 5 GHz `260.79 MB` (`My_movie_48 (4).mp4`, `v0.2.0-67mbps`) | Phone hotspot (still `802.11ac`, RX/TX `866.7 Mbps` PHY, `93%` signal — SoftAP stayed on Wi-Fi 5) | `70 MB/s` (`~560 Mbps`, `64.6%` of RX PHY) (`260,793,827 B` on disk, owner-reported) |
| Android → Windows 5 GHz peak (`exp/speed-120mbps`, `4 MiB` UDP buffers) | Phone hotspot (`802.11ac` Ch 149, RX/TX `866.7 Mbps` PHY, `93%` signal) | **`77 MB/s` (`~616 Mbps`, `71.1%` of RX PHY)** — **+10% vs `70 MB/s`**, **+57% vs `49 MB/s`** (owner-reported peak) |
| Android → Windows `2,787 B` PNG (auto-receive) | 1 tap, 0 prompts | `67 ms`, first byte `21 ms` |

## Loopback Transport Benchmarks (`exp/speed-120mbps`, Release, Windows)

| Case | Default OS UDP Buffer | `4 MiB` UDP Buffer (`socket2`) | Note |
| --- | --- | --- | --- |
| In-mem QUIC `BBR 4s 512KiB` (256 MB) | `225.2 MB/s` (`lost=162`) | `219.9 MB/s` (`lost=0`) | Zero loss |
| In-mem QUIC `BBR 8s 512KiB` (256 MB) | `188.4 MB/s` (`lost=32,583`) | `209.0 MB/s` (`lost=0`) | `32,583 → 0` drops |
| In-mem QUIC `CUBIC 1s 512KiB` (256 MB) | `231.7 MB/s` (`lost=2,217`) | **`251.7 MB/s` (`lost=0`)** | Fast w/o RF loss |
| In-mem QUIC `CUBIC 4s 512KiB` (256 MB) | `88.2 MB/s` (`lost=1,037`) | **`240.6 MB/s` (`lost=0`)** | **2.73×**, zero loss |
| End-to-end `250 MB` single video (BBR) | — | **`210.1 MB/s` (`1,190 ms`, `td 93 ms`, `lost=0`)** | `v=0 ms`, `p=0 ms` |
| End-to-end `50x5 MB` batch (BBR `4s 512K d2`) | — | **`210.1 MB/s` (`1,190 ms`, `td 79 ms`)** | `v=0 ms`, `p=11 ms` |
| End-to-end `5 MB` photo (cold, BBR) | — | **`64.9 MB/s` (`77 ms`, `td 79 ms`, `lost=0`)** | Outcome < teardown |
