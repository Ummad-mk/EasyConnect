# EasyConnect Wire Protocol (`easyconnect/1`)

## Transport

- **Protocol:** QUIC (RFC 9000) with **TLS 1.3 only**
- **ALPN:** `easyconnect/1`
- **Authentication:** Mutual TLS 1.3 (both peers present self-signed X.509 certificates and verify TLS 1.3 handshake signatures). Trust is determined exclusively by pinned SHA-256 certificate fingerprints or an explicit mutually confirmed pairing flow.
- **Discovery:** DNS-SD over mDNS as `_easyconnect._udp.local.` carrying minimal TXT records (`id` rotating/opaque hint when hidden, `proto`, `vis`). Personal device names and capabilities are **not** broadcast to unauthenticated discovery in `trusted` mode.

## Framing

Every control stream carries length-prefixed UTF-8 JSON frames:

```text
+------------------+----------------------------+
| length (u32 BE)  | UTF-8 JSON payload         |
+------------------+----------------------------+
```

- Length is validated **before** memory allocation.
- `MAX_FRAME` (authenticated peers): `16 MiB`
- `MAX_UNTRUSTED_HELLO` (unauthenticated peers): `2 MiB`
- `MAX_CONTROL_FRAME` (status/pairing/clipboard control): `1 MiB`
- Unknown future protocol major versions are rejected immediately.

## Message Types

| Message | Direction | Purpose |
|---|---|---|
| `Hello` | Client → Server | Protocol version, claimed `DeviceId` (verified against cert), device name, OS, `SessionPurpose`, capability set |
| `HelloAck` | Server → Client | Negotiated protocol version, server `DeviceId`, name, OS, capabilities |
| `PairRequest` | Client → Server | Single-use invite ID, nonce commitment, requested display alias |
| `PairConfirm` | Both | Mutual confirmation (`ok: bool`) bound to TLS 1.3 exporter verification code |
| `Ping` / `Pong` | Both | Bounded health check with sequence ID |
| `PermissionRequest` / `PermissionDecision` | Both | Explicit capability grant request and user decision |
| `TransferOffer` | Sender → Receiver | Transfer ID, manifest items, total bytes, expiry |
| `TransferAccept` / `TransferReject` | Receiver → Sender | Decision, resume byte offsets per file item, reason |
| `FileHeader` | Sender → Receiver | Unidirectional stream header: `transfer_id`, `item_index`, `offset` |
| `TransferDone` | Sender → Receiver | BLAKE3 hex digests for each regular file |
| `TransferOutcome` | Receiver → Sender | Verified completion status or structured failure reason |
| `TransferCancel` | Both | Graceful cancellation of an active transfer |
| `ClipboardOffer` / `ClipboardData` | Both | Event ID, origin device, MIME type, TTL, digest, bounded payload |
| `DeviceStatus` | Both | Battery percentage, charging flag, link quality (authorized only) |
| `Error` / `Goodbye` | Both | Structured error code and clean session termination |

## Pairing Protocol

1. Device A creates a `PairingInvite`:
   - `version = 1`
   - `invite_id`: 128-bit random hex
   - `nonce`: 256-bit random hex (single-use, never logged)
   - `fingerprint`: A's SHA-256 certificate fingerprint
   - `endpoint`: local `SocketAddr`
   - `expires_at`: unix timestamp (default +120 seconds)
2. Device B scans/parses the QR invite, connects over QUIC/mTLS 1.3, and verifies that the server's TLS certificate fingerprint **matches** `invite.fingerprint`.
3. Both peers derive a 6-digit confirmation code via RFC 5705 `export_keying_material`:
   - Label: `b"easyconnect pairing v1"`
   - Context: `SHA-256(invite_id || ":" || nonce || ":" || initiator_fp || ":" || responder_fp)`
4. Both peers send `PairConfirm { ok: true }` only after user confirmation.
5. On mutual `ok == true`, both persist trust with **minimal default permissions** (`transfer_receive: Prompt`, all sensitive capabilities `Deny`).
6. The invite is immediately marked consumed so replays are rejected.

## EasyDrop Transfer Flow

1. Sender validates local sources and builds a manifest of normalized relative paths (Unicode NFC, `/` separator).
2. Receiver validates every path against traversal, absolute/UNC/device prefixes, Windows reserved names, alternate data streams, control characters, and case collisions.
3. Receiver checks available disk space and transfer quotas, then replies with `TransferAccept { resume_offsets }`.
4. Regular files stream on unidirectional QUIC streams (`FileHeader` + raw bytes from `offset`) into `<name>.ecpart` staging files.
5. Sender sends `TransferDone` with BLAKE3 hashes. Receiver verifies every file hash before atomically renaming staging files into the destination directory (never overwriting existing files without explicit handling; auto-numbering collisions).
6. Received files are never opened or executed automatically.
