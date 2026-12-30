# Security Policy

## Scope

EasyConnect is a local-first, server-free cross-OS device continuity application built in Rust. Security-sensitive areas include:

- Cryptographic identity generation and OS keystore protection (`connect-identity`, Windows DPAPI).
- Pairing invitations, nonces, expiry, and mutual TLS 1.3 verification (`connect-transport`).
- Wire framing, bounds checks, and capability/permission enforcement (`connect-protocol`, `connect-core`).
- File manifest validation, path traversal containment, staging, and BLAKE3 verification (`connect-transfer`).
- Local Windows named-pipe IPC ACLs and session isolation (`connect-ipc`).

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately through GitHub Security Advisories on this repository (`https://github.com/Ummad-mk/EasyConnect/security/advisories/new`) or contact the maintainer directly via the email listed on the repository owner's profile.

Include:
1. Affected crate, file, or protocol version.
2. Reproduction steps or minimal proof of concept.
3. Expected vs. actual security boundary behavior.
4. Any suggested remediation.

## Security Boundaries & Honest Limitations

- No centralized backend reduces server-side data-breach risk; it does **not** make a device immune to local malware, compromised trusted peers, or unsafe pairing.
- Pairing and TLS integration should receive independent cryptographic/security review before broad public use.
- Received files are **never** auto-opened or auto-executed.
- Sensitive capabilities (remote control, notifications, remote files, clipboard sync) are **default-deny** and require explicit per-peer grants.
