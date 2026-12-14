//! Property tests for API key hashing, AES-GCM, and header token extraction.
//!
//! Raise case count with `PROPTEST_CASES` (default 256).

use http::{HeaderMap, HeaderValue};
use proptest::prelude::*;
use router_auth::{
    api_token_fingerprint, bearer_token, hash_api_key_sha256, hashes_equal, verify_api_key_hash,
    Aes256GcmEncryptor, Encryptor, ROUTER_KEY_HEADER,
};

proptest! {
    /// Hash is always 64 hex chars; verify(token, hash(token)) is true; wrong token fails.
    #[test]
    fn hash_verify_roundtrip(token in "\\PC{1,128}") {
        let hash = hash_api_key_sha256(&token);
        prop_assert_eq!(hash.len(), 64);
        prop_assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
        prop_assert!(verify_api_key_hash(&token, &hash));
        if token != "other-token" {
            prop_assert!(!verify_api_key_hash("other-token", &hash));
        }
    }

    /// Fingerprint never panics; ASCII tokens keep schema prefix/suffix lengths.
    #[test]
    fn fingerprint_lengths(token in "\\PC{16,128}") {
        let (hash, prefix, suffix) = api_token_fingerprint(&token);
        prop_assert_eq!(hash.len(), 64);
        prop_assert!(token.starts_with(&prefix));
        prop_assert!(token.ends_with(&suffix) || suffix.is_empty());
        if token.is_ascii() && token.len() > 12 {
            prop_assert_eq!(prefix.len(), 8);
            prop_assert_eq!(suffix.len(), 4);
            prop_assert_eq!(&token[..8], prefix.as_str());
            prop_assert_eq!(&token[token.len() - 4..], suffix.as_str());
        }
    }

    /// hashes_equal is reflexive and rejects length mismatches.
    #[test]
    fn hashes_equal_properties(a in "[0-9a-f]{0,64}", b in "[0-9a-f]{0,64}") {
        prop_assert!(hashes_equal(&a, &a));
        if a.len() != b.len() {
            prop_assert!(!hashes_equal(&a, &b));
        } else {
            prop_assert_eq!(hashes_equal(&a, &b), a == b);
        }
    }

    /// AES-GCM encrypt → decrypt round-trips; wrong AAD fails; short ciphertext errs.
    #[test]
    fn aes_gcm_roundtrip(
        plaintext in prop::collection::vec(any::<u8>(), 0..256),
        external_id in "[a-z0-9_-]{1,32}",
        provider in "[a-z]{1,16}",
    ) {
        let key = [9u8; 32];
        let enc = Aes256GcmEncryptor::new(&key);
        let ct = enc
            .encrypt(&plaintext, &external_id, &provider)
            .expect("encrypt");
        let pt = enc
            .decrypt(&ct, &external_id, &provider)
            .expect("decrypt");
        prop_assert_eq!(pt, plaintext);
        prop_assert!(enc.decrypt(&ct, "other-id", &provider).is_err());
        prop_assert!(enc.decrypt(&ct[..12.min(ct.len())], &external_id, &provider).is_err());
    }

    /// Header precedence: x-weave-router-key wins over Bearer and x-api-key.
    #[test]
    fn header_precedence(
        router_key in "[A-Za-z0-9_]{4,32}",
        bearer in "[A-Za-z0-9_]{4,32}",
        x_api in "[A-Za-z0-9_]{4,32}",
    ) {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {bearer}")).unwrap(),
        );
        headers.insert("x-api-key", HeaderValue::from_str(&x_api).unwrap());
        headers.insert(
            ROUTER_KEY_HEADER,
            HeaderValue::from_str(&router_key).unwrap(),
        );
        let resolved = router_auth::routing_token_from_headers(&headers);
        prop_assert_eq!(resolved.as_deref(), Some(router_key.as_str()));
    }

    /// bearer_token accepts case-insensitive Bearer and rejects empty/non-bearer.
    #[test]
    fn bearer_token_parser(
        scheme in prop_oneof![Just("Bearer"), Just("bearer"), Just("BEARER"), Just("Basic"), Just("Token")],
        token in prop::option::of("[A-Za-z0-9._-]{1,64}"),
    ) {
        let header = match &token {
            Some(t) => format!("{scheme} {t}"),
            None => scheme.to_string(),
        };
        let parsed = bearer_token(&header);
        if scheme.eq_ignore_ascii_case("bearer") {
            prop_assert_eq!(parsed.as_deref(), token.as_deref());
        } else {
            prop_assert!(parsed.is_none());
        }
    }
}
