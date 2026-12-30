//! Local self-signed X.509 device identity backed by [`KeyStore`].

use std::path::Path;

use connect_core::{ConnectError, DeviceId, Fingerprint, Result};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use crate::keystore::KeyStore;

const CERT_FILE: &str = "device-cert.der";
const KEY_FILE: &str = "device-key.sealed";

/// Local cryptographic device identity.
#[derive(Clone)]
pub struct Identity {
    pub cert: CertificateDer<'static>,
    key_pkcs8_der: Vec<u8>,
    pub fingerprint: Fingerprint,
    pub device_id: DeviceId,
}

impl Identity {
    /// Load an existing identity from `dir`, or generate and seal a new one if absent.
    ///
    /// Fails closed if either file exists but cannot be read or unsealed — never silently
    /// regenerates a new identity (which would orphan pairings).
    pub fn load_or_create(dir: &Path, keystore: &dyn KeyStore) -> Result<Self> {
        let cert_path = dir.join(CERT_FILE);
        let key_path = dir.join(KEY_FILE);

        let cert_exists = cert_path.exists();
        let key_exists = key_path.exists();

        if cert_exists && key_exists {
            let cert_bytes = std::fs::read(&cert_path)?;
            let sealed_key = std::fs::read(&key_path)?;
            let key_bytes = keystore.unseal(&sealed_key)?;
            return Self::from_parts(CertificateDer::from(cert_bytes), key_bytes);
        }

        if cert_exists != key_exists {
            return Err(ConnectError::KeyStore(
                "partial identity state found; refusing to regenerate silently".into(),
            ));
        }

        std::fs::create_dir_all(dir)?;
        let identity = Self::generate()?;
        let sealed = keystore.seal(&identity.key_pkcs8_der)?;

        write_atomic(&key_path, &sealed, true)?;
        write_atomic(&cert_path, identity.cert.as_ref(), false)?;
        Ok(identity)
    }

    /// Generate a fresh ephemeral identity (useful for tests).
    pub fn generate() -> Result<Self> {
        let key_pair = rcgen::KeyPair::generate()
            .map_err(|e| ConnectError::KeyStore(format!("generate keypair: {e}")))?;
        let params = rcgen::CertificateParams::new(vec!["easyconnect.local".to_string()])
            .map_err(|e| ConnectError::KeyStore(format!("cert params: {e}")))?;
        let cert = params
            .self_signed(&key_pair)
            .map_err(|e| ConnectError::KeyStore(format!("self-sign cert: {e}")))?;
        let cert_der = cert.der().clone();
        let key_der = key_pair.serialize_der();
        Self::from_parts(cert_der, key_der)
    }

    fn from_parts(cert: CertificateDer<'static>, key_pkcs8_der: Vec<u8>) -> Result<Self> {
        let fingerprint = cert_fingerprint(&cert)?;
        let device_id = fingerprint.device_id();
        Ok(Self {
            cert,
            key_pkcs8_der,
            fingerprint,
            device_id,
        })
    }

    /// Returns a cloned PKCS#8 private key suitable for `rustls`.
    pub fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_pkcs8_der.clone()))
    }
}

/// Compute SHA-256 [`Fingerprint`] of a DER-encoded X.509 certificate.
pub fn cert_fingerprint(cert: &CertificateDer<'_>) -> Result<Fingerprint> {
    let digest = ring::digest::digest(&ring::digest::SHA256, cert.as_ref());
    Fingerprint::from_digest_bytes(digest.as_ref())
}

fn write_atomic(path: &Path, bytes: &[u8], _restrict_mode: bool) -> Result<()> {
    let tmp = path.with_extension("tmp");
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        if _restrict_mode {
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, bytes)?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keystore::default_keystore;

    #[test]
    fn identity_persists_with_default_keystore_and_fails_on_partial() {
        let dir = tempfile::tempdir().unwrap();
        let ks = default_keystore();
        let a = Identity::load_or_create(dir.path(), ks.as_ref()).unwrap();
        let b = Identity::load_or_create(dir.path(), ks.as_ref()).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        assert_eq!(a.device_id, b.device_id);

        // Removing only the key file must error loudly instead of regenerating.
        std::fs::remove_file(dir.path().join(KEY_FILE)).unwrap();
        assert!(Identity::load_or_create(dir.path(), ks.as_ref()).is_err());
    }
}
