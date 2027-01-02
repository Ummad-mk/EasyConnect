<p align="center">
  <img src="android/app/src/main/res/drawable-xhdpi/easyconnect_logo.png" width="104" alt="EasyConnect">
</p>

# EasyConnect

Send files between Windows and Android over a local network or phone hotspot. Pair once, choose a device, and share in either direction. Both devices can send and receive at the same time. Transfers run directly between devices without a cloud relay or account.

**[Published releases](https://github.com/Ummad-mk/EasyConnect/releases)** · Windows x64 · Android ARM64 · AGPL-3.0-or-later

**Local Wi-Fi highlights** · **84 MB/s** observed Windows → Android peak · **81.5 MB/s** best verified 256 MiB download to the phone · **77.2 MB/s** best verified 256 MiB upload from the phone. [See test conditions and sustained results](#performance).

[Installation](#installation) · [First transfer](#first-transfer) · [Performance](#performance) · [Build](#build) · [Troubleshooting](#troubleshooting)

## Installation

| Platform | Package | How to install |
| --- | --- | --- |
| Windows 10 or 11 x64 | `EasyConnect-0.7.1-Windows-x64-Setup.exe` | Close any portable copy. Run Setup and open EasyConnect from Start. Installation is per user. |
| Android 8.0+ ARM64 | `EasyConnect-0.7.1-Android-arm64.apk` | Open the signed APK on the phone. If prompted, allow installation from the file manager you trust. |
| Existing development phone | `EasyConnect-0.7.1-Android-arm64-debug-update.apk` | Only for an existing installation signed with the same debug certificate. Keep this build private. |

Build outputs live in `target/installers` and are excluded from Git. The Windows installer has no Authenticode signature. Check the SHA-256 digest against a trusted copy of the package manifest before running it. The Android release certificate SHA-256 fingerprint for this build is `0c64831611e27512bd5f22b75bcb2a19d524d766b68b591eb4ded51b27fc8ae9`.

**Upgrading Android** — Android requires a matching signing certificate. A release APK cannot replace a debug install in place. Uninstalling clears the app identity, pairing records, settings and any files still held privately. Save pending files before switching builds and pair again afterward.

## First transfer

1. Connect both devices to the same local network. A phone hotspot also works. Allow EasyConnect on the trusted Windows network when prompted.
2. Open **Pair device** on Windows. Enter its eight-digit invitation code on Android. Compare the separate six-digit confirmation on both screens. Accept only if they match.
3. Choose the paired device. Drag files into the Windows window, use the file picker, or choose EasyConnect from Android's Share menu.
4. Approve the incoming request. Open **Active Transfers** for progress or **Activity** for completed transfers and average speed.
5. Look in **Downloads** on the receiving device. Windows also supports a custom destination. Android publishes completed files from private staging into Downloads.

| Where | What you can do |
| --- | --- |
| Send files | Select files, folders or clipboard content. On Windows, enable the optional Explorer command in Settings. |
| Devices | Rename a device, review trust and choose whether to ask every time or automatically accept from that device. |
| Settings | Change appearance, performance, visibility and sharing preferences. High Performance is the default. |
| Android background sharing | Choose **Enable background sharing** and allow notifications. The receiver can stay available after closing the window and restart after reboot. Force stopping the app pauses sharing until you open it again. Review battery restrictions under **Settings → Startup & background**. |
| Windows notifications | Install EasyConnect using the Windows installer to register its notification identity. Select an incoming request alert to open EasyConnect and review it. |
| EasyClip | Opt in for a trusted destination. Android restricts clipboard reads to focused apps. Bring EasyConnect to the foreground after copying. The Windows agent queues text for a compatible EasyClip client. |
| PC to Android clipboard | In Android **Settings → Clipboard**, enable **Receive from** for the paired PC. On Windows choose **Clipboard**. Open the phone alert and choose **Copy** or **Dismiss**. Only the latest item is held in memory, for up to five minutes. |

## Performance

The following measurements come from **development builds** on a Galaxy A55 5 GHz hotspot and an Intel AX203 Windows laptop. They are observations from one setup. The installer builds include later changes to Android upload buffering, diagnostics and the live speed display.

### Local Wi-Fi speeds

The highest reported Windows-to-phone reading was **84 MB/s (672 Mbps)**. This was a live observation during development. The best verified 256 MiB file averages were **81.5 MB/s** to the phone and **77.2 MB/s** to the PC. MB/s means one million bytes per second. Whole-file timing runs from acceptance through verification and excludes pairing and approval.

| Test on the local hotspot | Windows → Android | Android → Windows |
| --- | ---: | ---: |
| Reported live EasyConnect peak | **84 MB/s** | **77 MB/s** in an earlier build |
| Best recorded 256 MiB file average | 81.5 MB/s | 77.2 MB/s |
| Three 1 GB files sent separately | 78.5, 75.0, 77.3 MB/s | 31.6, 32.2, 34.2 MB/s |
| Mean of those three runs | **76.9 MB/s** | **32.7 MB/s** |
| Separate raw TCP test, approximate range | 80–84 MB/s | 40–80.6 MB/s |

The separate TCP test bypassed EasyConnect. The highest reported Wi-Fi link rate was **866.7 Mbps** (108.3 MB/s before overhead). It changed during testing, especially on Android uploads. A 120 MB/s payload would require more than 960 Mbps of link capacity once overhead is included. These figures measure local traffic only.

### Speed and consistency

The three sequential 1 GB downloads to the phone stayed above 70 MB/s and took roughly **12.7–13.3 seconds** each. Uploads to the PC took **29.2–31.6 seconds** each, calculated from the rounded rates below. The faster 256 MiB results did not carry over to long uploads.

An earlier three-run spot check recorded **70.9, 76.1 and 37.1 MB/s** (61.4 MB/s mean). Its file size and synchronized link samples were unavailable, so it is excluded from the utilization tables. The data cannot isolate the cause of the third-run drop. For comparisons, record the direction, file size, device temperature and negotiated link rate throughout each run. Use the verified average in Activity to compare builds.

### One file at a time

Each run used a 1 GB synthetic file (1,000,000,000 bytes). All six transfers completed and verified. The table reports useful file throughput divided by the sampled Wi-Fi link rate for the active direction.

| Direction | Run 1 | Run 2 | Run 3 | Mean utilization | Payload share of adapter bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Windows → Android | 72.4% | 69.2% | 71.4% | 71.0% | 94.8% |
| Android → Windows | 57.3% | 46.7% | 57.2% | 53.7% | 97.1% |

### Sending and receiving together

Each pair moved 1 GB each way with overlapping transfers. All six files verified. The elapsed time spans the first to last active adapter sample.

| Pair | Time for both files | Estimated shared utilization | Payload share |
| --- | ---: | ---: | ---: |
| 1 | 42.4 s | 53.2% | 95.64% |
| 2 | 42.0 s | 60.9% | 95.95% |
| 3 | 41.7 s | 57.4% | 95.92% |

Shared utilization sums the two estimated transmission times (file bits divided by the mean directional link rate) and divides by pair duration. Payload share uses file bytes divided by total Windows adapter bytes sent and received. Adapter counters include background traffic and omit some radio overhead. Neither measure directly captures airtime.

Combined payload throughput was **47.2–48.0 MB/s** across the three pairs, calculated from 2 GB divided by the time for both files to finish. The six simultaneous transfers and six sequential transfers moved **12 GB total**. All 12 files verified. Mean estimated shared utilization was **57.2%** and mean payload share was **95.84%**.

### Android upload history

The [test matrix](docs/test-matrix.md) records earlier experiments on different builds. The [77 MB/s result](https://github.com/Ummad-mk/EasyConnect/commit/e7f93d8) came from a separate Wi-Fi 5 hotspot test with 4 MiB UDP buffers. A later 256 MiB run averaged 77.2 MB/s. These are different samples.

| Android → Windows workload | Local payload speed | Test conditions |
| --- | ---: | --- |
| 12.85 MB video | 4.2–6.6 MB/s | 2.4 GHz, 10–14 ms to first byte |
| 12.85 MB video | 18.2–19.9 MB/s | 5 GHz, 12–26 ms to first byte |
| 60.86 MB file | 41.6 MB/s | 5 GHz, 1.463 s total |
| 169 MB video | 49 → 63.9 MB/s | Same file across two builds, 650 Mbps receive link |
| 260.79 MB video | 67 MB/s | 82.5% of the 650 Mbps receive link |
| Repeated large sends | 60–65 MB/s | No partial files left after the batch |
| Later reported peaks | 70 and 77 MB/s | 866.7 Mbps receive link, 64.6% and 71.1% utilization |

### Android upload tuning

| 512 MiB runs | Active transfer times | Mean estimated utilization |
| --- | --- | ---: |
| Earlier sender | 16.62 s, 17.12 s | 63.8% |
| Revised queue limit | 11.92 s, 13.95 s | 53.5% |

The received link rate rose between these tests. Faster completion alone cannot establish a gain from tuning. Sustained 75–80% utilization remains a target. Compare multiple runs with similar signal, thermal state and link rates. Check both elapsed time and utilization. The live Android meter samples recent bytes queued to QUIC. Activity reports an average after verification.

## Architecture and trust

| Component | Responsibility |
| --- | --- |
| `connect-ui`, `connect-agent`, `connect-ipc` | Native GPUI window, per-user Windows agent and named-pipe communication |
| `android/app`, `connect-mobile` | Kotlin, Jetpack Compose, Android file descriptors and JNI bridge |
| `connect-transport`, `connect-protocol` | Discovery, pairing, mutual TLS 1.3 over QUIC and bounded messages |
| `connect-transfer`, `connect-storage` | Path and space checks, staging, BLAKE3 integrity checks, history and preferences |
| `connect-core`, `connect-identity`, `connect-clipboard`, `connect-theme` | Shared types, peer identity, clipboard events and appearance |
| `connect-testkit` | Local integration tests for pairing, trust, transfer and recovery |

The sender pipelines reads, hashing and QUIC writes. Android can stream known-size file descriptors directly. Some content providers require a temporary copy. Interrupted transfers can reuse eligible staged data. Keep enough space for staging and final publication.

Use automatic acceptance only for devices you control. Disable clipboard sharing before copying private information. Sensitive-content filters cannot identify every secret. Revoke a lost device in Devices. Keep app state, keys, pairing codes and transfer logs out of issue reports.

## Build

Use Windows x64 with Visual Studio C++ build tools, Windows SDK, Rust 1.100 or newer and Inno Setup 6. Run these commands from the repository root in PowerShell.

```powershell
cargo test --locked --workspace
cargo build --locked --release -p connect-ui -p connect-agent
& "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer/windows.iss
```

For Android, install JDK 21, Gradle 9.1, Android SDK 35, build tools 35.0.0, NDK 27.3 and cargo-ndk. Set `ANDROID_HOME` and `ANDROID_NDK_HOME` to your SDK and NDK directories.

```powershell
rustup target add aarch64-linux-android
cargo install cargo-ndk --locked
cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --locked --release -p connect-mobile
gradle -p android :app:assembleDebug :app:assembleRelease
# Only when creating a new signing identity
./installer/sign-android.ps1 -CreateKey
```

For subsequent releases use `./installer/sign-android.ps1` without the switch. The script stores a private PKCS12 keystore and Windows user-protected password under `%LOCALAPPDATA%\EasyConnectSigning`. Keep a secure recoverable backup of the key and password. The DPAPI file alone is insufficient on another profile. A new key produces a different certificate. The development APK is under `android/app/build/outputs/apk/debug`.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| Device missing | Check both devices are on the same subnet, visibility is enabled and the access point permits peer traffic. Check the firewall for the agent and UDP port 44550. |
| Pairing expired | Generate a fresh invitation and compare both confirmation codes again. |
| Speed starts high and falls | Check the directional Wi-Fi link rate, phone temperature and background traffic. Compare the verified average with a repeat transfer. |
| Transfer waits for approval | Check the receiving device, notifications and the sender's per-device policy. |
| File missing on Android | Check Downloads access and available storage. Reopen EasyConnect to retry pending publication. |

## Project references

[Architecture](docs/architecture.md) · [Protocol](docs/protocol.md) · [EasyClip](docs/easyclip-integration.md) · [Permissions](docs/permissions.md) · [Compatibility](docs/compatibility.md) · [Test matrix](docs/test-matrix.md) · [Threat model](docs/threat-model.md) · [Security policy](SECURITY.md)

Licensed under the [GNU Affero General Public License v3.0 or later](LICENSE).
