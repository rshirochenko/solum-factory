//! AES-256-GCM helper for BYOK keys (`model_router_external_api_keys.key_ciphertext`).

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::rngs::SysRng;
use rand::TryRng;

use crate::error::AuthError;
use crate::key::{api_token_fingerprint, hash_api_key_sha256};

/// 12-byte nonce prepended to ciphertext (matches schema comment).
pub const AES_GCM_NONCE_LEN: usize = 12;

/// Encryptor for customer-supplied upstream provider keys.
pub trait Encryptor: Send + Sync {
    fn encrypt(
        &self,
        plaintext: &[u8],
        external_id: &str,
        provider: &str,
    ) -> Result<Vec<u8>, AuthError>;

    fn decrypt(
        &self,
        ciphertext: &[u8],
        external_id: &str,
        provider: &str,
    ) -> Result<Vec<u8>, AuthError>;
}

/// AES-256-GCM with `nonce || ciphertext` packing and AAD `externalID\\0provider`.
#[derive(Clone)]
pub struct Aes256GcmEncryptor {
    cipher: Aes256Gcm,
}

impl Aes256GcmEncryptor {
    /// Build from a raw 32-byte key.
    pub fn new(key: &[u8; 32]) -> Self {
        Self {
            cipher: Aes256Gcm::new(key.into()),
        }
    }

    /// Parse a 64-char hex key (or 44-char URL-safe/standard base64 of 32 bytes).
    pub fn from_key_material(raw: &str) -> Result<Self, AuthError> {
        let key = parse_encryption_key(raw)?;
        Ok(Self::new(&key))
    }
}

impl Encryptor for Aes256GcmEncryptor {
    fn encrypt(
        &self,
        plaintext: &[u8],
        external_id: &str,
        provider: &str,
    ) -> Result<Vec<u8>, AuthError> {
        let mut nonce_bytes = [0u8; AES_GCM_NONCE_LEN];
        SysRng
            .try_fill_bytes(&mut nonce_bytes)
            .map_err(|err| AuthError::Encryption(format!("OS CSPRNG failed: {err}")))?;
        let nonce = Nonce::from(nonce_bytes);
        let aad = aad_for(external_id, provider);
        let ciphertext = self
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|err| AuthError::Encryption(format!("encrypt: {err}")))?;

        let mut out = Vec::with_capacity(AES_GCM_NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    fn decrypt(
        &self,
        ciphertext: &[u8],
        external_id: &str,
        provider: &str,
    ) -> Result<Vec<u8>, AuthError> {
        if ciphertext.len() <= AES_GCM_NONCE_LEN {
            return Err(AuthError::Encryption(
                "ciphertext shorter than nonce".into(),
            ));
        }
        let (nonce_bytes, body) = ciphertext.split_at(AES_GCM_NONCE_LEN);
        let nonce_arr: [u8; AES_GCM_NONCE_LEN] = nonce_bytes
            .try_into()
            .map_err(|_| AuthError::Encryption("ciphertext nonce length mismatch".into()))?;
        let nonce = Nonce::from(nonce_arr);
        let aad = aad_for(external_id, provider);
        self.cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: body,
                    aad: &aad,
                },
            )
            .map_err(|err| AuthError::Encryption(format!("decrypt: {err}")))
    }
}

/// No-op encryptor for local tests without a configured key.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoOpEncryptor;

impl Encryptor for NoOpEncryptor {
    fn encrypt(
        &self,
        plaintext: &[u8],
        _external_id: &str,
        _provider: &str,
    ) -> Result<Vec<u8>, AuthError> {
        Ok(plaintext.to_vec())
    }

    fn decrypt(
        &self,
        ciphertext: &[u8],
        _external_id: &str,
        _provider: &str,
    ) -> Result<Vec<u8>, AuthError> {
        Ok(ciphertext.to_vec())
    }
}

/// Associated data binding ciphertext to installation external id + provider.
pub fn aad_for(external_id: &str, provider: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(external_id.len() + 1 + provider.len());
    aad.extend_from_slice(external_id.as_bytes());
    aad.push(0);
    aad.extend_from_slice(provider.as_bytes());
    aad
}

/// Fingerprint helpers for BYOK rows (`key_prefix` / `key_suffix` / `key_fingerprint`).
pub fn byok_fingerprint(raw_key: &str) -> (String, String, String) {
    let (_, prefix, suffix) = api_token_fingerprint(raw_key);
    // Fingerprint column is VARCHAR(64); store the SHA-256 hex of the raw key.
    let fingerprint = hash_api_key_sha256(raw_key);
    (fingerprint, prefix, suffix)
}

fn parse_encryption_key(raw: &str) -> Result<[u8; 32], AuthError> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let bytes = hex::decode(trimmed)
            .map_err(|err| AuthError::Encryption(format!("bad hex key: {err}")))?;
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        return Ok(key);
    }

    use base64::Engine;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(trimmed))
        .map_err(|err| AuthError::Encryption(format!("bad base64 key: {err}")))?;
    if decoded.len() != 32 {
        return Err(AuthError::Encryption(format!(
            "encryption key must be 32 bytes, got {}",
            decoded.len()
        )));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&decoded);
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_aad_binding() {
        let key = [7u8; 32];
        let enc = Aes256GcmEncryptor::new(&key);
        let ct = enc
            .encrypt(b"sk-ant-secret", "inst-ext", "anthropic")
            .unwrap();
        assert!(ct.len() > AES_GCM_NONCE_LEN);
        let pt = enc.decrypt(&ct, "inst-ext", "anthropic").unwrap();
        assert_eq!(pt, b"sk-ant-secret");
        assert!(enc.decrypt(&ct, "other", "anthropic").is_err());
        assert!(enc.decrypt(&ct, "inst-ext", "openai").is_err());
    }

    #[test]
    fn aad_golden_bytes() {
        assert_eq!(aad_for("abc", "openai"), b"abc\0openai");
    }

    #[test]
    fn parse_hex_key() {
        let hex_key = "00".repeat(32);
        let enc = Aes256GcmEncryptor::from_key_material(&hex_key).unwrap();
        let ct = enc.encrypt(b"x", "e", "p").unwrap();
        assert_eq!(enc.decrypt(&ct, "e", "p").unwrap(), b"x");
    }

    #[test]
    fn byok_fingerprint_matches_hash_and_prefix_suffix_lengths() {
        let raw = "sk-ant-byok-material-abcdefghijklmnop";
        let (fingerprint, prefix, suffix) = byok_fingerprint(raw);
        assert_eq!(fingerprint, hash_api_key_sha256(raw));
        assert_eq!(fingerprint.len(), 64);
        assert_eq!(prefix.len(), 8);
        assert_eq!(suffix.len(), 4);
        assert_eq!(&raw[..8], prefix);
        assert_eq!(&raw[raw.len() - 4..], suffix);
    }

    #[test]
    fn parse_encryption_key_rejects_garbage_and_accepts_base64() {
        assert!(Aes256GcmEncryptor::from_key_material("not-a-key").is_err());
        assert!(Aes256GcmEncryptor::from_key_material("ab").is_err());
        // 64 chars, not all hex → must not take the hex branch.
        let almost_hex = format!("{}g", "0".repeat(63));
        assert_eq!(almost_hex.len(), 64);
        assert!(Aes256GcmEncryptor::from_key_material(&almost_hex).is_err());

        use base64::Engine;
        let raw = [9u8; 32];
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
        let enc = Aes256GcmEncryptor::from_key_material(&b64).unwrap();
        let ct = enc.encrypt(b"plain", "ext", "openai").unwrap();
        assert_eq!(enc.decrypt(&ct, "ext", "openai").unwrap(), b"plain");

        // Wrong length base64 payload must fail (not silently accept).
        let short = base64::engine::general_purpose::STANDARD.encode([1u8; 16]);
        assert!(Aes256GcmEncryptor::from_key_material(&short).is_err());
    }

    #[test]
    fn noop_encryptor_is_identity() {
        let enc = NoOpEncryptor;
        let pt = b"keep-me";
        assert_eq!(enc.encrypt(pt, "e", "p").unwrap(), pt);
        assert_eq!(enc.decrypt(pt, "e", "p").unwrap(), pt);
    }
}
