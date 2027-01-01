//! OS-backed private key sealing trait and Windows DPAPI implementation.

#[cfg(target_os = "windows")]
use connect_core::ConnectError;
use connect_core::Result;

/// Seals and unseals device private key material for storage at rest.
pub trait KeyStore: Send + Sync {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>>;
    fn unseal(&self, sealed: &[u8]) -> Result<Vec<u8>>;
}

/// Returns the platform default keystore (DPAPI on Windows).
pub fn default_keystore() -> Box<dyn KeyStore> {
    #[cfg(target_os = "windows")]
    {
        Box::new(DpapiKeyStore)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Box::new(MemoryKeyStore)
    }
}

/// Pass-through keystore intended for unit tests and non-Windows platforms
/// where Unix file mode `0600` (or Android Keystore / Apple Keychain) applies.
#[derive(Default)]
pub struct MemoryKeyStore;

impl KeyStore for MemoryKeyStore {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        Ok(plaintext.to_vec())
    }

    fn unseal(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        Ok(sealed.to_vec())
    }
}

/// Windows Data Protection API (DPAPI) keystore bound to the current user profile.
#[cfg(target_os = "windows")]
#[derive(Default)]
pub struct DpapiKeyStore;

#[cfg(target_os = "windows")]
impl KeyStore for DpapiKeyStore {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
        };

        let input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(plaintext.len())
                .map_err(|_| ConnectError::KeyStore("key material too large".into()))?,
            pbData: plaintext.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` points to valid memory for the duration of this call;
        // `output.pbData` is freed via `LocalFree` after copying.
        unsafe {
            CryptProtectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .map_err(|e| ConnectError::KeyStore(format!("DPAPI CryptProtectData failed: {e}")))?;
            let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
            Ok(bytes)
        }
    }

    fn unseal(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
        };

        let input = CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(sealed.len())
                .map_err(|_| ConnectError::KeyStore("sealed key too large".into()))?,
            pbData: sealed.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` points to valid memory for the duration of this call;
        // `output.pbData` is freed via `LocalFree` after copying.
        unsafe {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .map_err(|e| ConnectError::KeyStore(format!("DPAPI CryptUnprotectData failed: {e}")))?;
            let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
            Ok(bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn dpapi_round_trip_seals_bytes() {
        let ks = DpapiKeyStore;
        let secret = b"easyconnect-test-private-key-material";
        let sealed = ks.seal(secret).unwrap();
        assert_ne!(sealed.as_slice(), secret.as_slice());
        let unsealed = ks.unseal(&sealed).unwrap();
        assert_eq!(unsealed.as_slice(), secret.as_slice());
    }
}
