//! Versioned `easyconnect/1` protocol messages.

use connect_core::{Capability, DeviceId, DeviceOs, PermissionDecision};
use serde::{Deserialize, Serialize};

/// Session intent announced in [`Hello`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPurpose {
    Pair,
    Transfer,
    Control,
}

/// Top-level versioned envelope on a control stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello(Hello),
    HelloAck(HelloAck),
    PairRequest(PairRequest),
    PairConfirm(PairConfirm),
    Ping(Ping),
    Pong(Pong),
    PermissionRequest(PermissionRequest),
    PermissionDecisionMsg(PermissionDecisionMsg),
    TransferOffer(TransferOffer),
    TransferAccept(TransferAccept),
    TransferReject(TransferReject),
    TransferDone(TransferDone),
    TransferOutcome(TransferOutcome),
    TransferCancel(TransferCancel),
    ClipboardOffer(ClipboardOffer),
    ClipboardData(ClipboardData),
    DeviceStatus(DeviceStatus),
    Error(ErrorMessage),
    Goodbye(Goodbye),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub proto: u32,
    pub device_id: DeviceId,
    pub name: String,
    pub os: DeviceOs,
    pub purpose: SessionPurpose,
    #[serde(default)]
    pub supported_capabilities: Vec<Capability>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloAck {
    pub proto: u32,
    pub device_id: DeviceId,
    pub name: String,
    pub os: DeviceOs,
    #[serde(default)]
    pub supported_capabilities: Vec<Capability>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairRequest {
    pub invite_id: String,
    /// Client's nonce commitment bound into the TLS 1.3 RFC 5705 exporter context.
    pub nonce: String,
    pub display_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairConfirm {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ping {
    pub seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pong {
    pub seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub request_id: String,
    pub capability: Capability,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionDecisionMsg {
    pub request_id: String,
    pub capability: Capability,
    pub decision: PermissionDecision,
}

/// One item in an EasyDrop transfer manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferItem {
    /// Relative path using `/` separators in Unicode NFC.
    pub path: String,
    pub size: u64,
    #[serde(default)]
    pub dir: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferOffer {
    pub transfer_id: String,
    pub items: Vec<TransferItem>,
    pub total_bytes: u64,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferAccept {
    pub transfer_id: String,
    /// Verified existing byte offset per item index for resuming.
    #[serde(default)]
    pub resume_offsets: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferReject {
    pub transfer_id: String,
    pub reason: String,
}

/// Header frame sent at the start of every unidirectional file stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileHeader {
    pub transfer_id: String,
    pub item_index: u32,
    pub offset: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferDone {
    pub transfer_id: String,
    /// Lowercase BLAKE3 hex digest for each item (empty string for directories).
    pub blake3_hashes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferOutcome {
    pub transfer_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferCancel {
    pub transfer_id: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardOffer {
    pub event_id: String,
    pub origin_device: DeviceId,
    pub mime_type: String,
    pub size: u64,
    pub blake3_digest: String,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardData {
    pub event_id: String,
    pub origin_device: DeviceId,
    pub mime_type: String,
    pub text: String,
    pub expires_at_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceStatus {
    pub battery_percent: Option<u8>,
    pub charging: Option<bool>,
    pub link_kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorMessage {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goodbye {
    pub reason: String,
}
