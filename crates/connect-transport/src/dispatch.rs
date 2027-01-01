//! Unified incoming QUIC session dispatcher supporting both EasyDrop transfers and EasyClip events.

use std::path::Path;

use connect_clipboard::PendingClipboardItem;
use connect_core::{Capability, ConnectError, PermissionPolicy, Result};
use connect_protocol::{
    ErrorMessage, MAX_CONTROL_FRAME, MAX_FRAME, Message, TransferOffer, TransferReject, read_frame,
    write_frame,
};

use crate::transfer_wire::ReceiveTimings;
use crate::{clipboard_wire, transfer_wire};

/// Outcome of handling a single incoming bidirectional control stream from an authenticated peer.
#[derive(Debug)]
pub enum IncomingPayload {
    Transfer {
        transfer_id: String,
        total_bytes: u64,
        item_count: usize,
    },
    Clipboard(PendingClipboardItem),
}

/// Accept one bidirectional control stream, inspect its first bounded message, enforce
/// per-peer `policy`, and dispatch to either EasyDrop (`TransferOffer`) or EasyClip (`ClipboardOffer`).
pub async fn receive_incoming<F>(
    conn: &quinn::Connection,
    dest_root: &Path,
    policy: &PermissionPolicy,
    approve_transfer: F,
) -> Result<IncomingPayload>
where
    F: FnOnce(&TransferOffer) -> bool,
{
    let (payload, _timings) = receive_incoming_timed(conn, dest_root, policy, approve_transfer).await?;
    Ok(payload)
}

/// Same as [`receive_incoming`], also returning [`ReceiveTimings`] for file transfers.
pub async fn receive_incoming_timed<F>(
    conn: &quinn::Connection,
    dest_root: &Path,
    policy: &PermissionPolicy,
    approve_transfer: F,
) -> Result<(IncomingPayload, Option<ReceiveTimings>)>
where
    F: FnOnce(&TransferOffer) -> bool,
{
    let (mut send, mut recv) = conn
        .accept_bi()
        .await
        .map_err(|e| ConnectError::Transport(format!("accept incoming stream: {e}")))?;

    let first = read_frame::<_, Message>(&mut recv, MAX_FRAME).await?;
    match first {
        Message::TransferOffer(offer) => {
            if !policy.is_permitted(Capability::TransferReceive) {
                let _ = write_frame(
                    &mut send,
                    &Message::TransferReject(TransferReject {
                        transfer_id: offer.transfer_id.clone(),
                        reason: "transfer_receive denied by peer policy".into(),
                    }),
                    MAX_CONTROL_FRAME,
                )
                .await;
                let _ = send.finish();
                return Err(ConnectError::PermissionDenied(
                    Capability::TransferReceive.as_str().into(),
                ));
            }
            let (transfer_id, total_bytes, item_count, timings) =
                transfer_wire::receive_transfer_offer_with_timings(
                    conn,
                    send,
                    recv,
                    offer,
                    dest_root,
                    approve_transfer,
                )
                .await?;
            Ok((
                IncomingPayload::Transfer {
                    transfer_id,
                    total_bytes,
                    item_count,
                },
                Some(timings),
            ))
        }
        Message::ClipboardOffer(offer) => {
            let item = clipboard_wire::receive_clipboard_offer(send, recv, offer, policy).await?;
            Ok((IncomingPayload::Clipboard(item), None))
        }
        other => {
            let _ = write_frame(
                &mut send,
                &Message::Error(ErrorMessage {
                    code: "unsupported_session".into(),
                    message: format!("unexpected opening message: {other:?}"),
                }),
                MAX_CONTROL_FRAME,
            )
            .await;
            let _ = send.finish();
            Err(ConnectError::Protocol(format!(
                "unexpected opening message: {other:?}"
            )))
        }
    }
}
