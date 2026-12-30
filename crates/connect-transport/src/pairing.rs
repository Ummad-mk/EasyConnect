//! Authenticated QR/nonce pairing handshake over QUIC / mTLS 1.3.

use connect_core::{ConnectError, DeviceOs, Fingerprint, Result, normalize_device_name};
use connect_identity::{InviteRegistry, PairingInvite};
use connect_protocol::{
    Hello, HelloAck, MAX_CONTROL_FRAME, MAX_UNTRUSTED_HELLO, Message, PROTOCOL_VERSION,
    PairConfirm, PairRequest, SessionPurpose, read_frame, write_frame,
};

use crate::tls;

/// Outcome of a mutually confirmed pairing handshake.
#[derive(Clone, Debug)]
pub struct PairedPeer {
    pub fingerprint: Fingerprint,
    pub name: String,
    pub os: DeviceOs,
    pub verification_code: String,
}

/// Initiate pairing against a scanned [`PairingInvite`].
/// `confirm` receives the 6-digit verification code and peer name and returns `true` if the user accepts.
pub async fn pair_as_initiator<F>(
    conn: &quinn::Connection,
    my_fp: &Fingerprint,
    my_name: &str,
    invite: &PairingInvite,
    responder_fp: &Fingerprint,
    confirm: F,
) -> Result<PairedPeer>
where
    F: FnOnce(&str, &str) -> bool,
{
    if responder_fp != &invite.fingerprint {
        return Err(ConnectError::KeyMismatch {
            device_id: invite.fingerprint.device_id().to_string(),
        });
    }

    let (mut send, mut recv) = conn
        .open_bi()
        .await
        .map_err(|e| ConnectError::Transport(format!("open pairing stream: {e}")))?;

    let hello = Message::Hello(Hello {
        proto: PROTOCOL_VERSION,
        device_id: my_fp.device_id(),
        name: normalize_device_name(my_name),
        os: DeviceOs::current(),
        purpose: SessionPurpose::Pair,
        supported_capabilities: vec![],
    });
    write_frame(&mut send, &hello, MAX_CONTROL_FRAME).await?;

    let ack = match read_frame::<_, Message>(&mut recv, MAX_CONTROL_FRAME).await? {
        Message::HelloAck(a) => a,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected HelloAck, got {other:?}"
            )));
        }
    };
    if ack.proto != PROTOCOL_VERSION {
        return Err(ConnectError::VersionMismatch {
            local: PROTOCOL_VERSION,
            remote: ack.proto,
        });
    }
    if ack.device_id != responder_fp.device_id() {
        return Err(ConnectError::KeyMismatch {
            device_id: ack.device_id.to_string(),
        });
    }

    let req = Message::PairRequest(PairRequest {
        invite_id: invite.invite_id.clone(),
        nonce: invite.nonce.clone(),
        display_name: normalize_device_name(my_name),
    });
    write_frame(&mut send, &req, MAX_CONTROL_FRAME).await?;

    let code = tls::pairing_code(conn, &invite.invite_id, &invite.nonce, my_fp, responder_fp)?;
    let user_ok = confirm(&code, &ack.name);

    let confirm_msg = Message::PairConfirm(PairConfirm {
        ok: user_ok,
        reason: if user_ok {
            None
        } else {
            Some("declined by user".into())
        },
    });
    write_frame(&mut send, &confirm_msg, MAX_CONTROL_FRAME).await?;
    let _ = send.finish();

    let remote_confirm = match read_frame::<_, Message>(&mut recv, MAX_CONTROL_FRAME).await? {
        Message::PairConfirm(c) => c,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected PairConfirm, got {other:?}"
            )));
        }
    };

    if !user_ok || !remote_confirm.ok {
        return Err(ConnectError::Pairing(
            remote_confirm
                .reason
                .unwrap_or_else(|| "pairing declined".into()),
        ));
    }

    Ok(PairedPeer {
        fingerprint: responder_fp.clone(),
        name: normalize_device_name(&ack.name),
        os: ack.os,
        verification_code: code,
    })
}

/// Handle an incoming pairing handshake, verifying and atomically consuming the invite.
pub async fn pair_as_responder<F>(
    conn: &quinn::Connection,
    my_fp: &Fingerprint,
    my_name: &str,
    initiator_fp: &Fingerprint,
    registry: &mut InviteRegistry,
    confirm: F,
) -> Result<PairedPeer>
where
    F: FnOnce(&str, &str) -> bool,
{
    let (mut send, mut recv) = conn
        .accept_bi()
        .await
        .map_err(|e| ConnectError::Transport(format!("accept pairing stream: {e}")))?;

    let hello = match read_frame::<_, Message>(&mut recv, MAX_UNTRUSTED_HELLO).await? {
        Message::Hello(h) => h,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected Hello, got {other:?}"
            )));
        }
    };
    if hello.proto != PROTOCOL_VERSION {
        return Err(ConnectError::VersionMismatch {
            local: PROTOCOL_VERSION,
            remote: hello.proto,
        });
    }
    if hello.device_id != initiator_fp.device_id() {
        return Err(ConnectError::KeyMismatch {
            device_id: hello.device_id.to_string(),
        });
    }
    if hello.purpose != SessionPurpose::Pair {
        return Err(ConnectError::Protocol("expected pairing session".into()));
    }

    let ack = Message::HelloAck(HelloAck {
        proto: PROTOCOL_VERSION,
        device_id: my_fp.device_id(),
        name: normalize_device_name(my_name),
        os: DeviceOs::current(),
        supported_capabilities: vec![],
    });
    write_frame(&mut send, &ack, MAX_CONTROL_FRAME).await?;

    let pair_req = match read_frame::<_, Message>(&mut recv, MAX_CONTROL_FRAME).await? {
        Message::PairRequest(r) => r,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected PairRequest, got {other:?}"
            )));
        }
    };

    let invite = match registry.verify_and_consume(&pair_req.invite_id, &pair_req.nonce) {
        Ok(i) => i,
        Err(e) => {
            let _ = write_frame(
                &mut send,
                &Message::PairConfirm(PairConfirm {
                    ok: false,
                    reason: Some(e.to_string()),
                }),
                MAX_CONTROL_FRAME,
            )
            .await;
            let _ = send.finish();
            return Err(e);
        }
    };

    let code = tls::pairing_code(
        conn,
        &invite.invite_id,
        &invite.nonce,
        initiator_fp,
        my_fp,
    )?;
    let peer_name = normalize_device_name(&pair_req.display_name);
    let user_ok = confirm(&code, &peer_name);

    let remote_confirm = match read_frame::<_, Message>(&mut recv, MAX_CONTROL_FRAME).await? {
        Message::PairConfirm(c) => c,
        other => {
            return Err(ConnectError::Protocol(format!(
                "expected PairConfirm, got {other:?}"
            )));
        }
    };

    let local_confirm = Message::PairConfirm(PairConfirm {
        ok: user_ok,
        reason: if user_ok {
            None
        } else {
            Some("declined by user".into())
        },
    });
    write_frame(&mut send, &local_confirm, MAX_CONTROL_FRAME).await?;
    let _ = send.finish();

    if !user_ok || !remote_confirm.ok {
        return Err(ConnectError::Pairing("pairing declined".into()));
    }

    Ok(PairedPeer {
        fingerprint: initiator_fp.clone(),
        name: peer_name,
        os: hello.os,
        verification_code: code,
    })
}
