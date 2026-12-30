//! Local device identity, OS keystore sealing (Windows DPAPI), and single-use pairing invites.

pub mod device_identity;
pub mod keystore;
pub mod pairing;

pub use device_identity::{Identity, cert_fingerprint};
#[cfg(target_os = "windows")]
pub use keystore::DpapiKeyStore;
pub use keystore::{KeyStore, MemoryKeyStore, default_keystore};
pub use pairing::{InviteRegistry, PairingInvite, format_pairing_code};
