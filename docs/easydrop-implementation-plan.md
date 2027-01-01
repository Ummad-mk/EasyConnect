# EasyDrop implementation plan — target 3–4× current transfer speed

**Status** · Proposed

Ship a Windows Explorer share action that opens a paired-device picker, sends files and folders, and shows the result in a local activity view. An offline device can be selected and the transfer starts when it is reachable again. Incoming offers require approval by default. The receiver can opt in to automatic receipt from a specific paired device.

The primary comparison is Windows ↔ Android against Mac ↔ iPhone, in both directions. Use Windows ↔ Windows as an early engineering test. Start the Android prototype alongside Windows discovery work so phone wake time, background limits, and storage costs inform the design early.

## What counts as faster and smoother

These are proposed targets. AirDrop and EasyDrop hardware measurements are pending.

| Measure | Target for each matched workload and direction |
| --- | --- |
| Share to file ready | At least **20% less time** than AirDrop at both the median and 95th percentile. Start with the selection ready and the first share action. Stop when all files are available to open at the destination. Include discovery, user actions, preparation, transfer, and finalization. |
| Repeat sharing | One recipient selection after invoking Share and zero receiver prompts for explicitly opted-in devices. Match or beat AirDrop's action count. Keep a pinned device in the same position as availability changes. |
| Perceived responsiveness | Show visible feedback within **100 ms** at p95 after invoking Share and selecting a recipient. Show a cached paired-device list within **250 ms** at p95. Distinguish checking, online, and waiting. |
| Reliability | At least **99.5%** of 1,000 ordinary sends complete on the first user attempt and match or exceed the measured AirDrop success rate. Require zero corrupt, overwritten, or duplicate deliveries. Count automatic retries in elapsed time. |
| Recovery | Resume within **3 seconds at p95** after both apps can communicate again, with no need to reselect files or repeat a valid approval. Measure the full interruption separately, including time waiting for the phone to wake. |
| Ease of use | Run a counterbalanced comparison with at least 12 people using both systems. At least 9 prefer EasyDrop for repeat sharing. Record wrong-device selections, prompts, manual retries, and time to find the received file. |

### Benchmark protocol

1. Prepare identical local files on each sender. Test a 5 MB photo, 50 photos totaling 250 MB, a 1 GB video, and 1,000 small files totaling 100 MB. Use the same original bytes and check destination digests after timing. Track first-time setup and manual approval separately from the paired, automatic path.
2. Match hardware generations and radio capabilities as closely as possible. Record device models, OS and app versions, power state, distance, network setup, and actual connection path where observable. Alternate product order in the same room. Test a quiet shared LAN, a congested LAN, and no shared access point separately. Report unsupported cases and differences between device pairs.
3. Record both screens on one external camera for comparable start and end timestamps. Use the same operator and interaction script. Separate a recent repeat send from a fresh connection after idle. Log EasyDrop stage durations locally to explain slow runs. Keep failed attempts and timeouts in the results, with a predefined timeout per workload.
4. Use 30 runs per case for development and at least 100 per case for release timing. Report sample size, median, p95, first-attempt success, and uncertainty for each case. If the measured lead is inconclusive, collect more runs. Publish a speed claim only for configurations that clear the targets. Windows-only results cannot establish a phone-to-PC win.

## Speed target against EasyConnect revision `5b9ec56`

Use release builds of this revision as the fixed baseline. Target **3× median speed, stretching to 4×**, separately for each workload and direction. For the same payload, divide baseline elapsed time by candidate elapsed time. A 12-second baseline needs 4 seconds for 3× or 3 seconds for 4×. Report p95 alongside the median and reject regressions in p95 or reliability. Keep the AirDrop comparison separate.

| Workload | Primary measurement | First experiment |
| --- | --- | --- |
| 50 photos, 250 MB total | Time from first send to all 50 verified and ready | Batch Android sends into one offer and connection. Compare against 50 existing single sends with user think time excluded. Report Windows batch results separately. |
| 500 MB video and 1 GB video | Verified payload MB/s from first payload received through final publication, plus full send time | Separate provider read, network, storage write, and verification costs. Test each direction. |
| 1,000 small files | Verified files per second including manifest and publication | Profile metadata access, per-file scheduling, and final renames. |
| One 5 MB photo sent repeatedly | Selection to verified completion, cold and warm | Reuse the Android runtime and connection. Count startup, handshake, and teardown separately. |

### 0. Establish the ceiling before tuning

Add a release-mode benchmark in `connect-testkit` and on-device timing in `connect-mobile`. Use monotonic durations on each endpoint and a common transfer ID. Capture selection, source open, connection, offer, first receiver read, last write, verification, publication, outcome, and UI completion. The existing sender's `first_byte_ms` measures completion of the first local write. It misses Android setup and receiver arrival.

Measure in-memory QUIC throughput, standalone disk and Android provider reads, destination writes, and BLAKE3 speed on the same devices. Record CPU, peak memory, retries, loss, and time blocked on queues. Alternate baseline and candidate with identical data, power state, and network. Use loopback to isolate CPU costs and physical devices to decide what ships.

For large files, compare baseline throughput to the slowest sustained stage. If baseline is already above one-third of that ceiling, reaching 3× requires improving the limiting stage or changing the path. A 4× time reduction requires removing at least 75% of elapsed time. Use measured critical-path time to prioritize work. Do not add estimated gains from overlapping stages.

### 1. Batch Android photo sends first

`MainActivity.kt` handles one shared URI. Both mobile send functions in `crates/connect-mobile/src/lib.rs` build a runtime, bind an endpoint, connect, send, and wait for shutdown per invocation. The Rust sender already supports multiple files.

- Add Android multi-select and `ACTION_SEND_MULTIPLE`. Pass one batch through `NativeBridge.kt` to one manifest, offer, approval, and QUIC connection. Open descriptors lazily within the active stream limit. Close each on success, failure, or cancellation.
- Keep the existing direct Storage Access Framework descriptor path for known-size sources. For unknown sizes, check provider metadata and descriptor length. If still unknown, design a negotiated bounded streaming mode with enforced quotas. Until supported, surface the limitation before sending. Test a 500 MB video with **zero full-file cache writes**. Exercise non-seekable providers and revoked access.
- Reuse a lifecycle-owned runtime and endpoint across sends. Support sequential offers on a trusted connection at both ends before caching sessions. Allow one active offer per connection until incoming streams can be routed unambiguously. Expire sessions on revocation, network change, or idle timeout. Move endpoint shutdown outside the user-visible completion path after receipt confirmation.

### 2. Reduce the receiver's verification delay

`receive_transfer_offer` waits for all files and the final hash list, then calls `finalize_verified_file` serially. Each call synchronously rereads the full staged file on an async worker.

- Return the item index and completed staging path from each writer. Start bounded background readback and hashing as files close, overlapping remaining network transfers. Compare results by manifest index when the sender's hashes arrive. Publish only verified files. Preserve full staged-file verification on resume.
- For a single large video, benchmark incremental readback of completed ranges while the remainder arrives. Retain full verification if concurrent reads compete with writes. Measure the gap between the last received byte and confirmed completion.
- Reject duplicate indices, inconsistent resume offsets, and short files. Test cancellation, corruption, disk-full errors, and lost completion replies before increasing concurrency.

### 3. Tune the existing pipeline

`crates/connect-transport/src/transfer_wire.rs` already uses bounded Tokio channels in both directions, four parallel files, depth four, and single-pass sender hashing. Both loops allocate fresh 512 KiB buffers. The receiver fills a complete buffer or waits for EOF before handing data to disk.

1. Recycle a bounded pool of buffers per stream. Test two reusable buffers against the current queue and measure allocation count, queue stalls, CPU, and peak memory.
2. Sweep **1 / 2 / 4 / 8 concurrent files** at fixed chunk size on both ends. For the best configurations, compare 64, 128, 256, and 512 KiB chunks and queue depths 1, 2, and 4. Change one variable at a time. Keep the smallest configuration within 5% of best throughput that passes latency and memory checks.
3. Drain completed tasks while scheduling more files so errors surface early and completed task records stay bounded. Run the 1,000-file workload and verify stable memory. Parallel files benefit batches. A single video still uses one stream.

### 4. Change the network path only when measurements justify it

`tls.rs` already configures BBR, a 256 KiB initial window, 16 MiB per stream, 64 MiB connection windows, and 16 incoming unidirectional streams. Compare the current profile with Quinn defaults on quiet and congested Wi-Fi. Inspect loss, RTT, flow-control stalls, and CPU before changing windows. If a single stream underuses the path while multiple streams saturate it, prototype negotiated file ranges with bounded writes, complete range accounting, resume, and whole-file verification. If Wi-Fi is saturated, test a direct link or hotspot and report its setup cost separately.

### 5. Decide what ships

Land each change independently with a baseline comparison. Run the combined candidate against the original revision using the benchmark protocol above. Record device pair, direction, workload, median, p95, MB/s, peak memory, success count, and measured ratio in the test matrix. Report unsupported cases and every missed target. Keep a 3× photo-batch result scoped to photo batches.

## Component boundaries

```mermaid
flowchart LR
    Explorer["Windows Explorer"] --> UI["Share picker and activity view"]
    UI -->|"Per-user named pipe"| Agent["connect-agent"]
    Agent -->|"Peers, policies, queue, history"| DB[("Local SQLite")]
    Agent -->|"Discovery and authenticated sessions"| Transport["connect-transport"]
    Agent -->|"Source validation and verified finalization"| Files["connect-transfer"]
    Transport <-->|"EasyDrop over QUIC"| Peer["Windows peer, then Android"]
```

The agent owns job creation, scheduling, policy, and state transitions. The UI submits paths and displays agent state. Transport owns candidate discovery and sessions. Transfer code owns staging and file verification. Storage handles durable operations and migration. Pairing and file transfers use the existing EasyConnect identity and wire protocol.

## Milestones

| Order | Work | Acceptance check |
| --- | --- | --- |
| 1. Establish the baseline | Run the AirDrop reference suite. Instrument EasyDrop discovery, connection, preparation, offer, first byte, last byte, verification, and publication. Record a two-PC baseline. Keep device names and paths out of timing logs. | A timing breakdown identifies the largest delays for each workload. Existing IPC clients and the CLI pass their established flows. |
| 2. Make paired peers reachable | Consume discovery updates and expire stale candidates. List paired peers immediately from SQLite. Reuse a live session or dial current candidates and the last authenticated endpoint with bounded retries. Refresh discovery and attempts after wake or a network change. Keep manual endpoint entry for multicast failures. | Two PCs discover and connect without internet. A peer that changes IP is found again. With mDNS suppressed, a reachable manual or cached endpoint works. An unverified endpoint never marks a peer reachable. |
| 3. Make the send queue durable | Store each job's selected sources, destination peer, transfer identity, and progress. Wake the worker on enqueue, connection, network return, and startup. Recover interrupted jobs with bounded backoff and one active worker per job. Persist receiver checkpoints and completion receipts. | A send submitted while the receiver is offline starts automatically when it returns. Disconnects and process restarts resume a partially transferred item. A retry after a lost completion reply returns the previous result. |
| 4. Ship the Windows sharing flow | Build standalone `connect-ui` with EasyShell-compatible themes, local QR generation, agent startup, and an Explorer Share picker. Pass multi-selection to `SendLocalFiles`. Show peers, incoming offers, progress, cancel, retry, Open and Show in folder. Use the existing offer claim and decision model. | Install, pair, share, and receive without PowerShell or internet. Closing the picker leaves the transfer running. |
| 5. Add automatic receipt and qualify Windows | Add receiver-side per-peer opt-in and a user-selected inbox. Apply existing grants, quotas, and path checks on each offer. Recheck trust and approval before resuming or publishing files. Run the physical release checks below and record results in the test matrix. | New pairings prompt by default. An opted-in peer sends in one click. Revocation prevents subsequent resume or publication. Both Windows PCs pass the hardware gates. |
| Parallel with 2–5. Extend Android | Add an offline QR camera scanner, Android Keystore sealing through the Rust `KeyStore` interface, and incoming notifications with Accept and Decline. Replace the listener's unconditional approval callback with explicit decisions and per-peer opt-in. Preserve URI access where available and request reselection if access expires. | Pair and send both ways without a terminal. Verify identity survives restart, declined transfers write no files, and a 500 MB video starts streaming without a cache copy. |
| 6. Tune and compare | Run the performance experiments against the baseline, then repeat the complete comparison and user study on release builds. | Record each passing and failing scenario in the test matrix. Prioritize the stage responsible for the largest remaining delay in the slowest 5% of sends. |

## Transfer and IPC decisions

- **One user submission, one persistent transfer ID.** A retry of the same IPC operation returns the existing job. A new deliberate send of the same files creates a new transfer. The current path-derived transfer ID needs to change to support this distinction. Treat reusing an operation ID with different input as a conflict.
- **Bind resume to the authenticated sender and the same transfer manifest.** Track staged offsets and published items separately. If a source moves or changes, stop and ask the user to reselect it. Verify final content before publishing. Persist the planned destination so recovery between file publication and database update can reconcile the existing file and avoid duplicate copies. Validate this crash window and the case where the receiver completes but its reply is lost.
- **Expose state through existing IPC.** Extend job lookup compatibly with state, confirmed bytes, total bytes when available, and a typed reason. Start with polling while the picker or activity view is visible. Use distinct states for preparing, waiting for device, waiting for approval, sending, verifying, complete, canceled, and failed. Add an additive local-send cancellation route if the existing cancellation contract belongs to remote browsing.
- **Recheck permissions at the point of use.** Offline queueing records user intent. Permission to transmit and publish is evaluated again on retry and reconnect. Automatic receipt is a separate receiver policy with explicit opt-in. Keep received files closed until the user opens them.
- **Keep the existing protocol where possible.** Reuse the offer, offset, integrity, and outcome flow. If completion replay or a new resume guarantee needs wire changes, document old-peer behavior and negotiate support before enabling it.

## Windows release gates

Treat the timing targets as hypotheses until milestone 1 establishes a baseline. Measure on two representative Windows PCs on the same Wi-Fi with paired peers and a running agent. Record warm-session and fresh-connection results separately, with at least 30 runs per scenario.

| Scenario | Pass condition |
| --- | --- |
| Device picker | A reachable paired device is shown in under **1 second at p95** from opening the picker. Measure when the row becomes reachable separately from when its cached name first appears. |
| One-click send | First payload byte arrives in under **2 seconds at p95** from Send for a regular file to an online device with auto-receive enabled. Time folder enumeration separately. |
| Large transfer recovery | A file larger than **4 GB** completes with the expected digest after Wi-Fi loss, Windows sleep, sender restart, and receiver restart. Test each interruption and the lost completion reply. Verify one final copy and no overwritten files. |
| Network changes | A queued send proceeds after the peer wakes or changes address. Verify cached or manual fallback with multicast blocked and a clear waiting state when traffic between devices is blocked. |
| Permissions and errors | Cover opt-out, decline, expiry, revocation while queued or interrupted, moved or changed source files, low disk space, name collisions, and cancellation. Check both the resulting files and the status shown to the user. |
| Compatibility and headless operation | Existing supported CLI and IPC flows pass. Closing Explorer, EasyShell, or the picker during an active send does not interrupt the agent. |

## Risks and open decisions

| Owner | Decision or risk | Resolve by |
| --- | --- | --- |
| Windows UI | Choose Explorer integration and per-user install and uninstall behavior for the Windows versions EasyConnect supports. | Before milestone 4 implementation. |
| Agent and storage | Set queue, retry, and partial-file retention limits and define cancellation behavior after an item is published. | During milestone 3 contract review. |
| Transport | Determine whether cached endpoint attempts materially improve discovery latency across network changes. | During milestone 2 physical checks. |
| Android | Establish which content providers allow persistent source access and which devices can receive while the app is in the background. | During the Android prototype alongside milestone 2. |

The first demo is a timed photo transfer in both directions between a Windows PC and an Android phone. Repeat it immediately, then repeat after the phone sleeps. Show the elapsed time, action count, and result alongside the corresponding AirDrop runs.
