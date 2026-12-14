//! `rk_` / `ra_` API key generation, fingerprinting, and verification.

use rand::rngs::SysRng;
use rand::TryRng;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::AuthError;

/// Routing data-plane key prefix (`rk_…`).
pub const API_KEY_PREFIX: &str = "rk";

/// Analytics read-only key prefix (`ra_…`).
pub const ANALYTICS_API_KEY_PREFIX: &str = "ra";

/// Random alphabet for key material (rejection-sampled for uniformity).
const ALPHA_NUMERIC: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// Random payload length after `{prefix}_`.
pub const ID_LENGTH: usize = 24;

/// Stored dashboard prefix length (`key_prefix` column, VARCHAR(16)).
pub const API_TOKEN_PREFIX_LEN: usize = 8;

/// Stored dashboard suffix length (`key_suffix` column, VARCHAR(4)).
pub const API_TOKEN_SUFFIX_LEN: usize = 4;

/// Generate a prefixed opaque id (`rk_…`, `kid_…`, …).
///
/// Matches upstream Weave `GenerateID`: `{prefix}_` + 24 alphanumeric chars
/// drawn with rejection sampling so every alphabet character is equally likely.
///
/// Entropy comes from [`SysRng`] (OS CSPRNG). Returns [`AuthError::Failed`] if
/// the OS RNG is unavailable.
pub fn generate_id(prefix: &str) -> Result<String, AuthError> {
    if prefix.len() > 10 {
        return Err(AuthError::Failed(
            "prefix must be 10 characters or less".into(),
        ));
    }

    let mut out = String::with_capacity(prefix.len() + 1 + ID_LENGTH);
    out.push_str(prefix);
    out.push('_');

    let limit = 256 - (256 % ALPHA_NUMERIC.len());
    let mut buf = [0u8; ID_LENGTH];
    let mut written = 0usize;
    let mut rng = SysRng;

    while written < ID_LENGTH {
        rng.try_fill_bytes(&mut buf)
            .map_err(|err| AuthError::Failed(format!("OS CSPRNG failed: {err}")))?;
        for &byte in &buf {
            if usize::from(byte) >= limit {
                continue;
            }
            out.push(ALPHA_NUMERIC[usize::from(byte) % ALPHA_NUMERIC.len()] as char);
            written += 1;
            if written == ID_LENGTH {
                break;
            }
        }
    }

    Ok(out)
}

/// Issue a new routing API key (`rk_…`).
pub fn generate_routing_key() -> Result<String, AuthError> {
    generate_id(API_KEY_PREFIX)
}

/// Whether `token` carries a known router key prefix (`rk_` / `ra_`).
pub fn has_api_key_prefix(token: &str) -> bool {
    token.starts_with(&format!("{API_KEY_PREFIX}_"))
        || token.starts_with(&format!("{ANALYTICS_API_KEY_PREFIX}_"))
}

/// Whether `token` is a routing-scoped `rk_` bearer.
pub fn is_routing_key(token: &str) -> bool {
    token.starts_with(&format!("{API_KEY_PREFIX}_"))
}

/// SHA-256 hex digest of the full raw token (stored in `key_hash`).
pub fn hash_api_key_sha256(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    hex::encode(digest)
}

/// Dashboard prefix/suffix for `model_router_api_keys` display columns.
///
/// Slices are UTF-8 safe (floor/ceil at char boundaries) so non-ASCII tokens
/// never panic. Routing keys are ASCII; BYOK material may be wider.
pub fn api_token_display_affixes(token: &str) -> (String, String) {
    if token.len() <= API_TOKEN_PREFIX_LEN + API_TOKEN_SUFFIX_LEN {
        return (token.to_string(), String::new());
    }
    let prefix_end = token.floor_char_boundary(API_TOKEN_PREFIX_LEN);
    let suffix_start = token.ceil_char_boundary(token.len() - API_TOKEN_SUFFIX_LEN);
    (
        token[..prefix_end].to_string(),
        token[suffix_start..].to_string(),
    )
}

/// Hash + 8-byte prefix + 4-byte suffix for `model_router_api_keys`.
pub fn api_token_fingerprint(token: &str) -> (String, String, String) {
    let hash = hash_api_key_sha256(token);
    let (prefix, suffix) = api_token_display_affixes(token);
    (hash, prefix, suffix)
}

/// Constant-time compare of a raw token against a stored SHA-256 hex hash.
pub fn verify_api_key_hash(raw_token: &str, expected_hash_hex: &str) -> bool {
    let actual = hash_api_key_sha256(raw_token);
    hashes_equal(&actual, expected_hash_hex)
}

/// Constant-time equality for two hex-encoded digests (or any equal-length byte strings).
pub fn hashes_equal(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn generate_id_accepts_max_prefix_len_and_rejects_longer() {
        let ok = "a".repeat(10);
        assert!(generate_id(&ok).is_ok());
        let too_long = "a".repeat(11);
        assert!(generate_id(&too_long).is_err());
    }

    #[test]
    fn generate_routing_key_format() {
        let key = generate_routing_key().unwrap();
        assert!(key.starts_with("rk_"));
        let rest = key.strip_prefix("rk_").unwrap();
        assert_eq!(rest.len(), ID_LENGTH);
        for ch in rest.chars() {
            assert!(ALPHA_NUMERIC.contains(&(ch as u8)), "bad char {ch}");
        }
    }

    #[test]
    fn fingerprint_matches_schema_lengths() {
        let key = generate_routing_key().unwrap();
        let (hash, prefix, suffix) = api_token_fingerprint(&key);
        assert_eq!(hash.len(), 64);
        assert_eq!(prefix.len(), API_TOKEN_PREFIX_LEN);
        assert_eq!(suffix.len(), API_TOKEN_SUFFIX_LEN);
        assert!(prefix.starts_with("rk_"));
        assert_eq!(&key[..API_TOKEN_PREFIX_LEN], prefix);
        assert_eq!(&key[key.len() - API_TOKEN_SUFFIX_LEN..], suffix);
        assert!(verify_api_key_hash(&key, &hash));
        assert!(!verify_api_key_hash("rk_not_the_same_token_xxxxx", &hash));
    }

    #[test]
    fn generate_id_charset_is_unbiased() {
        const SAMPLES: usize = 4000;
        let mut counts: HashMap<u8, usize> = HashMap::new();
        for _ in 0..SAMPLES {
            let id = generate_id("t").unwrap();
            for ch in id.strip_prefix("t_").unwrap().bytes() {
                *counts.entry(ch).or_default() += 1;
            }
        }
        let total = SAMPLES * ID_LENGTH;
        let expected = total as f64 / ALPHA_NUMERIC.len() as f64;
        let mut biased = 0usize;
        for &ch in &ALPHA_NUMERIC[..8] {
            if counts.get(&ch).copied().unwrap_or(0) as f64 > expected * 1.15 {
                biased += 1;
            }
        }
        assert_eq!(
            biased, 0,
            "first 8 alphabet characters must not be over-represented"
        );
    }

    #[test]
    fn hashes_equal_rejects_length_mismatch() {
        assert!(!hashes_equal("aa", "a"));
        assert!(hashes_equal("abcd", "abcd"));
    }

    #[test]
    fn fingerprint_utf8_safe_regression() {
        // proptest minimized: slicing at byte 8 previously panicked mid-codepoint.
        let token = " 🌀A𑒀𞹝🌀￼ a  a®AaA";
        let (hash, prefix, suffix) = api_token_fingerprint(token);
        assert_eq!(hash.len(), 64);
        assert!(token.starts_with(&prefix));
        assert!(token.ends_with(&suffix));
        assert!(verify_api_key_hash(token, &hash));
    }

    #[test]
    fn api_key_prefix_accepts_rk_and_ra_only() {
        assert!(has_api_key_prefix("rk_abcdefghijklmnopqrstuvwx"));
        assert!(has_api_key_prefix("ra_abcdefghijklmnopqrstuvwx"));
        assert!(!has_api_key_prefix("sk-ant-not-a-router-key"));
        assert!(!has_api_key_prefix(""));
        assert!(!has_api_key_prefix("rk"));
        assert!(!has_api_key_prefix("ra"));

        assert!(is_routing_key("rk_abcdefghijklmnopqrstuvwx"));
        assert!(!is_routing_key("ra_abcdefghijklmnopqrstuvwx"));
        assert!(!is_routing_key("sk-openai"));
    }

    #[test]
    fn fingerprint_short_token_keeps_empty_suffix() {
        // Length between (PREFIX-SUFFIX) and (PREFIX+SUFFIX) must stay on the short path.
        let short = "rk_short"; // len 8: > 8-4, <= 8+4
        assert!(short.len() > API_TOKEN_PREFIX_LEN.saturating_sub(API_TOKEN_SUFFIX_LEN));
        assert!(short.len() <= API_TOKEN_PREFIX_LEN + API_TOKEN_SUFFIX_LEN);
        let (hash, prefix, suffix) = api_token_fingerprint(short);
        assert_eq!(hash, hash_api_key_sha256(short));
        assert_eq!(prefix, short);
        assert!(suffix.is_empty());
        assert!(verify_api_key_hash(short, &hash));
    }

    #[test]
    fn fingerprint_affixes_survive_multibyte_utf8() {
        // "é" is 2 bytes; a fixed byte index of 8 lands mid-codepoint without
        // floor_char_boundary and used to panic (fuzz/Kani finding).
        let token = "rk_café_abc123XYZ"; // longer than prefix+suffix
        assert!(token.len() > API_TOKEN_PREFIX_LEN + API_TOKEN_SUFFIX_LEN);
        let (prefix, suffix) = api_token_display_affixes(token);
        assert!(!prefix.is_empty());
        assert!(token.starts_with(&prefix));
        assert!(token.ends_with(&suffix));
        let _ = api_token_fingerprint(token);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    /// Bound: compile-time UTF-8 token with `é` straddling byte 8 (PREFIX_LEN).
    /// Calls the production affix helper (not raw `floor`/`ceil`) so a
    /// regression to `token[..8]` fails this proof. Unwind 16 for
    /// `ceil_char_boundary`'s forward scan inside the helper.
    #[kani::proof]
    #[kani::unwind(16)]
    fn api_token_affix_indices_are_char_boundaries() {
        // 7 ASCII + U+00E9 (2 bytes) + 7 ASCII = 16 bytes; index 8 is mid-é.
        let token = "rk_cafe\u{e9}XXXXXXX";
        assert_eq!(token.len(), 16);
        let (prefix, suffix) = api_token_display_affixes(token);
        // Mid-codepoint PREFIX_LEN must floor before `é` (7 bytes of ASCII).
        assert_eq!(prefix.as_str(), "rk_cafe");
        assert!(!prefix.is_empty());
        assert!(!suffix.is_empty());
        assert!(token.starts_with(prefix.as_str()));
        assert!(token.ends_with(suffix.as_str()));
        // Short-token path (no panic, full token as prefix).
        let short = "rk_short";
        let (p2, s2) = api_token_display_affixes(short);
        assert_eq!(p2.as_str(), short);
        assert!(s2.is_empty());
    }
}
