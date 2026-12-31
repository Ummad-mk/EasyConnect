//! Universal clipboard exchange over an authenticated QUIC bidirectional stream.

use connect_clipboard::{
    PendingClipboardItem, now_unix, validate_incoming_offer, verify_incoming_data,
};
use connect_core::{ConnectError, PermissionPolicy, Result};
use connect_protocol::{
    ClipboardData, ClipboardOffer, ErrorMessage, MAX_CONTROL_FRAME, MAX_FRAME, Message, read_frame,
    write_frame,
};

/// Send a validated text clipboard event over an authenticated peer connection.
pub async fn send_clipboard(
    conn: &quinn::Connection,
    offer: &ClipboardOffer,
    data: &ClipboardData,
) -> Result<()> {
    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| ConnectError::Transport(format!("open clipboard stream: {e}")))?;
    write_frame(
        &mut send,
        &Message::ClipboardOffer(offer.clone()),
        MAX_CONTROL_FRAME,
    )
    .await?;
    write_frame(&mut send, &Message::ClipboardData(data.clone()), MAX_FRAME).await?;
    let _ = send.finish();

    match read_frame::<_, Message>(&mut recv, MAX_CONTROL_FRAME).await? {
        Message::Pong(_) => Ok(()),
        Message::Error(e) => Err(ConnectError::PermissionDenied(format!(
            "{}: {}",
            e.code, e.message
        ))),
        other => Err(ConnectError::Protocol(format!(
            "unexpected clipboard reply: {other:?}"
        ))),
    }
}

/// Receive and strictly validate an incoming clipboard event against `policy`.
pub async fn receive_clipboard(
    conn: &quinn::Connection,
    policy: &PermissionPolicy,
) -> Result<PendingClipboardItem> {
    let (send, mut recv) = conn
        .accept_bi()
        .await
        .map_err(|e| ConnectError::Transport(format!("accept clipboard stream: {e}")))?;

    let offer = match read_frame::<_, Message>(&mut recv, MAX_CONTROL_FRAME).await? {
        Message::ClipboardOffer(o) => o,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected ClipboardOffer, got {other:?}"
            )));
        }
    };

    receive_clipboard_offer(send, recv, offer, policy).await
}

/// Process an already-read [`ClipboardOffer`] on an accepted bidirectional stream.
pub async fn receive_clipboard_offer(
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    offer: ClipboardOffer,
    policy: &PermissionPolicy,
) -> Result<PendingClipboardItem> {
    let now = now_unix();
    if let Err(e) = validate_incoming_offer(&offer, policy, now) {
        let _ = write_frame(
            &mut send,
            &Message::Error(ErrorMessage {
                code: "clipboard_rejected".into(),
                message: e.to_string(),
            }),
            MAX_CONTROL_FRAME,
        )
        .await;
        let _ = send.finish();
        return Err(e);
    }

    let data = match read_frame::<_, Message>(&mut recv, MAX_FRAME).await? {
        Message::ClipboardData(d) => d,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected ClipboardData, got {other:?}"
            )));
        }
    };

    let verified = match verify_incoming_data(&offer, &data, now) {
        Ok(item) => item,
        Err(e) => {
            let _ = write_frame(
                &mut send,
                &Message::Error(ErrorMessage {
                    code: "clipboard_invalid".into(),
                    message: e.to_string(),
                }),
                MAX_CONTROL_FRAME,
            )
            .await;
            let _ = send.finish();
            return Err(e);
        }
    };

    write_frame(
        &mut send,
        &Message::Pong(connect_protocol::Pong { seq: 1 }),
        MAX_CONTROL_FRAME,
    )
    .await?;
    let _ = send.finish();
    Ok(verified)
}
