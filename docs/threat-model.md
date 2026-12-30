# EasyConnect Threat Model

## Assets Protected

1. Device private key (impersonation resistance).
2. Trust store & per-peer permission grants (authorization integrity).
3. Local filesystem (preventing traversal, overwrites, disk exhaustion, and malware auto-execution).
4. Local clipboard, notifications, and device status (confidentiality & consent).
5. Local IPC endpoint (preventing other OS users or remote clients from controlling the agent).

## Threat Analysis & Mitigations

| Threat | Mitigation |
|---|---|
| Fake nearby device / MITM | Mutual TLS 1.3, pinned SHA-256 cert fingerprints, QR invite fingerprint check, RFC 5705 exporter code bound to nonce + both fingerprints |
| Pairing replay / brute force | 256-bit single-use nonce, short TTL (default 120s), invite marked consumed on first use, rate-limited pending pairings |
| Changed peer key (compromise/reinstall) | Pinned identity mismatch fails closed; user must explicitly unpair & re-pair |
| Revoked peer continuing transfer | Revocation immediately removes trust, closes active sessions, and cancels in-flight transfers |
| Malicious filename / manifest | Strict relative-path validator rejects `..`, `.`, empty segments, leading `/`, drive letters, UNC paths, `CON`/`NUL`/`COM1`–`COM9`/`LPT1`–`LPT9`, ADS (`:`), trailing dot/space, control chars, and case-folded collisions |
| Oversized frame / OOM | Length prefix checked against strict tier cap (`MAX_UNTRUSTED_HELLO` / `MAX_CONTROL_FRAME` / `MAX_FRAME`) **before** allocation |
| Disk exhaustion / corrupt file | Pre-transfer disk-space probe, chunked streaming (never loads whole file in RAM), `.ecpart` staging, BLAKE3 verification before atomic finalize |
| Dangerous received file | No auto-open, no auto-execute, explicit receiver consent required by default |
| Local private key theft | Windows DPAPI (`CryptProtectData`, current-user scope) seals key bytes at rest |
| Local IPC impersonation | Named pipe scoped to `<user>-<session>`, `PIPE_REJECT_REMOTE_CLIENTS`, explicit SDDL restricting access to current user SID, SYSTEM, and Administrators; never returns raw private keys |
| Unauthenticated discovery leakage | `trusted` visibility mode omits personal names/capabilities from mDNS TXT records |

## Honest Residual Risks

- A compromised local OS user account (malware running as the same user) can access user-scoped DPAPI keys and the user's named pipe.
- Independent cryptographic/security review of pairing, transport, and file handling is required before broad public release.
- No centralized backend does **not** guarantee physical-layer isolation against malicious peers on the same LAN.
