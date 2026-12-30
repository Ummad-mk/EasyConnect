//! Versioned `easyconnect/1` wire messages and bounded framing.

pub mod framing;
pub mod messages;

pub use framing::{
    MAX_CONTROL_FRAME, MAX_FRAME, MAX_UNTRUSTED_HELLO, decode_frame, encode_frame, read_frame,
    write_frame,
};
pub use messages::*;

/// Wire protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// TLS ALPN identifier for `easyconnect/1`.
pub const ALPN: &[u8] = b"easyconnect/1";
