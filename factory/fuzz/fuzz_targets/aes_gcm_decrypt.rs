//! Fuzz AES-256-GCM decrypt against malformed ciphertext / AAD.

#![no_main]

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use router_auth::{Aes256GcmEncryptor, Encryptor};

#[derive(Debug, Arbitrary)]
struct Input<'a> {
    ciphertext: &'a [u8],
    external_id: &'a str,
    provider: &'a str,
    /// When true, encrypt a known plaintext first then flip one byte if possible.
    mutate_roundtrip: bool,
    plaintext: &'a [u8],
}

fuzz_target!(|input: Input<'_>| {
    let key = [0x42u8; 32];
    let enc = Aes256GcmEncryptor::new(&key);

    let mut ct = if input.mutate_roundtrip {
        match enc.encrypt(input.plaintext, input.external_id, input.provider) {
            Ok(bytes) => bytes,
            Err(_) => return,
        }
    } else {
        input.ciphertext.to_vec()
    };

    if input.mutate_roundtrip && !ct.is_empty() {
        let idx = ct.len() / 2;
        ct[idx] ^= 0xff;
    }

    let _ = enc.decrypt(&ct, input.external_id, input.provider);
    let _ = enc.decrypt(&ct, "other", input.provider);
    let _ = enc.decrypt(&ct[..ct.len().min(8)], input.external_id, input.provider);
});
