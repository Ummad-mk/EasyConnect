//! Bounded 4-byte big-endian length-prefixed JSON framing.
//!
//! Length headers are always validated against `max_bytes` **before** allocating the buffer.

use connect_core::{ConnectError, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Max frame size for authenticated peer sessions (16 MiB).
pub const MAX_FRAME: usize = 16 << 20;

/// Max initial `Hello` frame size from unauthenticated peers (2 MiB).
pub const MAX_UNTRUSTED_HELLO: usize = 2 << 20;

/// Max frame size for control/pairing/clipboard messages (1 MiB).
pub const MAX_CONTROL_FRAME: usize = 1 << 20;

/// Encode `value` into a length-prefixed frame, enforcing `max_bytes`.
pub fn encode_frame<T: Serialize>(value: &T, max_bytes: usize) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(value)
        .map_err(|e| ConnectError::Protocol(format!("serialize frame: {e}")))?;
    if payload.len() > max_bytes {
        return Err(ConnectError::FrameTooLarge {
            size: payload.len(),
            max: max_bytes,
        });
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| ConnectError::Protocol("frame exceeds u32 length".into()))?;
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode a single length-prefixed frame slice, validating bounds before parsing.
pub fn decode_frame<T: DeserializeOwned>(buf: &[u8], max_bytes: usize) -> Result<(T, usize)> {
    if buf.len() < 4 {
        return Err(ConnectError::Protocol("truncated frame header".into()));
    }
    let len = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if len == 0 {
        return Err(ConnectError::Protocol("empty frame payload".into()));
    }
    if len > max_bytes {
        return Err(ConnectError::FrameTooLarge {
            size: len,
            max: max_bytes,
        });
    }
    let end = 4usize
        .checked_add(len)
        .ok_or_else(|| ConnectError::Protocol("frame length overflow".into()))?;
    if buf.len() < end {
        return Err(ConnectError::Protocol("truncated frame payload".into()));
    }
    let val = serde_json::from_slice(&buf[4..end])
        .map_err(|e| ConnectError::Protocol(format!("deserialize frame: {e}")))?;
    Ok((val, end))
}

/// Read a single bounded length-prefixed frame from an async reader (e.g. QUIC `RecvStream`).
pub async fn read_frame<R, T>(reader: &mut R, max_bytes: usize) -> Result<T>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut hdr = [0u8; 4];
    reader
        .read_exact(&mut hdr)
        .await
        .map_err(|e| ConnectError::Protocol(format!("read frame header: {e}")))?;
    let len = u32::from_be_bytes(hdr) as usize;
    if len == 0 {
        return Err(ConnectError::Protocol("empty frame payload".into()));
    }
    if len > max_bytes {
        return Err(ConnectError::FrameTooLarge {
            size: len,
            max: max_bytes,
        });
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .await
        .map_err(|e| ConnectError::Protocol(format!("read frame payload: {e}")))?;
    serde_json::from_slice(&payload)
        .map_err(|e| ConnectError::Protocol(format!("deserialize frame: {e}")))
}

/// Write a single bounded length-prefixed frame to an async writer (e.g. QUIC `SendStream`).
pub async fn write_frame<W, T>(writer: &mut W, value: &T, max_bytes: usize) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let frame = encode_frame(value, max_bytes)?;
    writer
        .write_all(&frame)
        .await
        .map_err(|e| ConnectError::Protocol(format!("write frame: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{Message, Ping};

    #[test]
    fn frame_round_trip_and_bounds() {
        let msg = Message::Ping(Ping { seq: 42 });
        let bytes = encode_frame(&msg, MAX_CONTROL_FRAME).unwrap();
        let (decoded, consumed): (Message, usize) =
            decode_frame(&bytes, MAX_CONTROL_FRAME).unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(decoded, msg);

        // Oversized header must be rejected before allocation.
        let fake_huge = (u32::MAX).to_be_bytes();
        let err = decode_frame::<Message>(&fake_huge, MAX_UNTRUSTED_HELLO).unwrap_err();
        assert!(matches!(err, ConnectError::FrameTooLarge { .. }));

        // Encode enforces max_bytes too.
        let err = encode_frame(&msg, 4).unwrap_err();
        assert!(matches!(err, ConnectError::FrameTooLarge { .. }));
    }
}
