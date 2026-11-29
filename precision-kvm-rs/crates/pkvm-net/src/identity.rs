//! Self-signed certificate identity + SHA-256 fingerprint pinning.
//!
//! Ports `transport.py`'s security model: no CA validation — the *identity*
//! is the fingerprint of the DER certificate, compared constant-time after
//! the DTLS handshake. Persisted as raw DER files so a machine keeps a stable
//! fingerprint across restarts (peers pin us too).

use std::fs;
use std::path::Path;

use dimpl::DtlsCertificate;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::NetError;

const CERT_FILE: &str = "identity.cert.der";
const KEY_FILE: &str = "identity.key.der";

/// A machine's DTLS identity: one self-signed ECDSA cert + key.
#[derive(Clone)]
pub struct Identity {
    cert: DtlsCertificate,
}

impl Identity {
    /// Generate a fresh ECDSA P-256 self-signed identity.
    pub fn generate() -> Result<Self, NetError> {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(["pkvm.local".to_string()])
                .map_err(|e| NetError::Certificate(e.to_string()))?;
        Ok(Self {
            cert: DtlsCertificate {
                certificate: cert.der().to_vec(),
                private_key: signing_key.serialize_der(),
            },
        })
    }

    /// SHA-256 fingerprint of our certificate — lowercase hex, no colons,
    /// matching Python's `hashlib.sha256(der).hexdigest()`.
    pub fn fingerprint(&self) -> String {
        fingerprint_hex(&self.cert.certificate)
    }

    /// The `DtlsCertificate` dimpl needs for `Dtls::new_*`.
    pub fn certificate(&self) -> DtlsCertificate {
        self.cert.clone()
    }

    /// Persist as `identity.cert.der` + `identity.key.der` (0600 on unix).
    pub fn save(&self, dir: &Path) -> Result<(), NetError> {
        fs::create_dir_all(dir)?;
        fs::write(dir.join(CERT_FILE), &self.cert.certificate)?;
        let key_path = dir.join(KEY_FILE);
        fs::write(&key_path, &self.cert.private_key)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    /// Load a previously saved identity.
    pub fn load(dir: &Path) -> Result<Self, NetError> {
        let cert = fs::read(dir.join(CERT_FILE))?;
        let key = fs::read(dir.join(KEY_FILE))?;
        Ok(Self {
            cert: DtlsCertificate {
                certificate: cert,
                private_key: key,
            },
        })
    }

    /// Load, or generate+save if missing — the normal app path.
    pub fn load_or_generate(dir: &Path) -> Result<Self, NetError> {
        match Self::load(dir) {
            Ok(id) => Ok(id),
            Err(_) => {
                let id = Self::generate()?;
                id.save(dir)?;
                Ok(id)
            }
        }
    }
}

/// Lowercase-hex SHA-256 of a DER cert — the wire-comparable fingerprint.
pub fn fingerprint_hex(cert_der: &[u8]) -> String {
    let digest = Sha256::digest(cert_der);
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Constant-time fingerprint comparison. Accepts `AA:BB:` colon-separated
/// or bare lowercase hex on the `expected` side — the config/UI may carry
/// either, same as Python's `fingerprint.replace(":", "").lower()`.
pub fn fingerprints_match(expected: &str, actual_der: &[u8]) -> bool {
    let expected: String = expected
        .chars()
        .filter(|c| *c != ':')
        .flat_map(|c| c.to_lowercase())
        .collect();
    let actual = fingerprint_hex(actual_der);
    expected.as_bytes().ct_eq(actual.as_bytes()).into()
}

/// Constant-time token comparison — replaces `hmac.compare_digest`.
pub fn tokens_match(expected: &str, supplied: &str) -> bool {
    expected.as_bytes().ct_eq(supplied.as_bytes()).into()
}
