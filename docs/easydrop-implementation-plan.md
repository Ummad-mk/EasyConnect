# EasyDrop implementation plan — sustain 120 MB/s from Android to Windows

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

## 120 MB/s Android → Windows target

Use decimal MB throughout. The reported 50 MB/s requires a **2.4×** increase to sustain 120 MB/s. The [test matrix](test-matrix.md) also records 63.9 and 67 MB/s on experimental builds with different file sizes. Reproduce each workload with the same file and devices before comparing changes.

### 1. Qualify a network path with headroom

The Windows PC reported 866.7 Mbps transmit and receive on 5 GHz channel 149 using 802.11ac. That works out to **108.34 MB/s before overhead**. At that negotiated rate even an ideal transfer falls short of the **960 Mbps of payload** required for 120 MB/s. Recheck the link during transfer. The Intel AX203 driver reports 802.11ax support.

- Keep the existing connection as a regression case. Record both endpoints’ negotiated rates under load, direction, signal, and whether both devices share one radio channel.
- First test a PC connected to the access point by 2.5 GbE and the phone on a fast Wi-Fi 6 or better link. Confirm actual throughput. For a wireless-only setup, compare a faster access point with separate radios for the two devices or a direct connection where supported. Include setup time in the UX comparison.
- Measure sustained phone-to-PC throughput with an independent memory-to-memory test and then encrypted in-memory QUIC. Aim for at least 150 MB/s of application throughput in the independent test as a proposed engineering margin. Below 120 MB/s, investigate the path before tuning file I/O. Record the best repeatable speed on each supported path.

### 2. Establish the software baseline

The working tree at `c481fbd` includes Android multi-file sending, a shared runtime, direct descriptors for known-size files, reusable 512 KiB buffers, bounded scheduling, and inline BLAKE3 for fresh receives. Resume still validates the entire staged file. Preserve these optimizations and measure their costs separately.

Two release runs of the local `bench_easydrop` working copy produced the following results. Both endpoints ran on this Windows PC. Cold-case wall time includes endpoint teardown. These runs are exploratory and exclude the Android device and Wi-Fi.

| Workload | Run 1 | Run 2 |
| --- | ---: | ---: |
| 250 MB single video | 90.3 MB/s | 121.1 MB/s |
| 50 × 5 MB photo batch | 64.9 MB/s | 36.1 MB/s |
| 1,000 × 100 KB files | 39.5 MB/s | 40.8 MB/s |
| 250 MB local read and hash | 739.6 MB/s | 714.3 MB/s |

Extend the harness to report time through the verified receiver outcome separately from teardown. Log queue waits, CPU per core, memory, QUIC loss, RTT, congestion window, sender source-read rate, and receiver write rate. Match endpoint logs by transfer ID and use local monotonic clocks. Measure Android provider reads directly on the same video. Record any cache fallback and require zero full-file cache copies for the 500 MB known-size case.

### 3. Optimize the limiting stage

| Observation | Experiment and decision |
| --- | --- |
| Fast independent link, slow encrypted memory transfer | Profile QUIC packet processing, CPU, and socket drops. Compare the BBR configuration in `tls.rs` with Quinn defaults and measure packet batching. Change windows only when flow control stalls. |
| Fast in-memory QUIC, slow single video | Time Android descriptor reads and Windows staged writes independently. Compare 128, 256, and 512 KiB chunks and two versus four reusable buffers. Keep the smallest configuration within 5% of peak that preserves p95 latency and memory bounds. |
| Multiple files outperform a single video | Test 1, 2, 4, and 8 streams with the same total bytes. Set both ends for each experiment since the receiver currently caps at four. If one stream consistently limits throughput, prototype negotiated file ranges for seekable sources with bounded writes, exact range checks, resume, and whole-file verification. |
| Slow photo batches or repeat sends | Profile Android source opening, connection setup, and final publication. Test sequential offers on a reused trusted connection. Expire sessions on revocation or network changes. |
| Small files spend time in publication | Profile destination collision checks and renames. The local benchmark spent 809–824 ms publishing 1,000 files. Preserve unique destinations and crash recovery. |

### 4. Acceptance test

Run 30 fresh transfers per workload for development and 100 for release on a qualified physical link. Alternate baseline and candidate. Use identical, already-compressed 500 MB and 1 GB videos and an opted-in receiving device. Report each direction separately. Measure original bytes divided by elapsed time from sender connection start through verified receiver confirmation. Also report share-to-ready time, including any source preparation, and sustained payload rate during streaming.

- **Primary goal** — median Android → Windows speed of at least 120 MB/s for both videos. A 500 MB file takes at most 4.167 seconds and a 1 GB file at most 8.333 seconds at that rate. Calculate pass/fail from unrounded bytes and elapsed time.
- **Consistency** — report p95 elapsed time and fraction of runs reaching 120 MB/s. Reject p95 or reliability regressions on the original link. Include failed attempts, retries, and thermal slowdown in results.
- **Correctness** — require matching bytes, safe publication, cancellation, and successful resume after interruption. Keep the AirDrop comparison and the earlier 3–4× batch-speed aspiration separate from the absolute video target.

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
