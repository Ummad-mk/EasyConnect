//! Core domain types, capability/permission policies, connection state machine, and typed errors.

pub mod error;
pub mod permissions;
pub mod state;
pub mod types;

pub use error::{ConnectError, Result};
pub use permissions::{Capability, PermissionDecision, PermissionPolicy};
pub use state::{ConnectionEvent, ConnectionState, RetryBackoff};
pub use types::{DeviceId, DeviceOs, Fingerprint, PeerSummary, Visibility, normalize_device_name};
