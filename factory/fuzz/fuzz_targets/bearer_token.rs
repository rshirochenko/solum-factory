//! Fuzz Authorization bearer parsing and header token resolution.

#![no_main]

use arbitrary::Arbitrary;
use http::{HeaderMap, HeaderName, HeaderValue};
use libfuzzer_sys::fuzz_target;
use router_auth::{bearer_token, routing_token_from_headers};

#[derive(Debug, Arbitrary)]
struct Input<'a> {
    authorization: Option<&'a str>,
    router_key: Option<&'a str>,
    x_api_key: Option<&'a str>,
    goog_key: Option<&'a str>,
}

fn insert(headers: &mut HeaderMap, name: &str, value: &str) {
    let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
        return;
    };
    let Ok(value) = HeaderValue::from_str(value) else {
        return;
    };
    headers.insert(name, value);
}

fuzz_target!(|input: Input<'_>| {
    if let Some(auth) = input.authorization {
        let _ = bearer_token(auth);
    }

    let mut headers = HeaderMap::new();
    if let Some(v) = input.authorization {
        insert(&mut headers, "authorization", v);
    }
    if let Some(v) = input.router_key {
        insert(&mut headers, "x-weave-router-key", v);
    }
    if let Some(v) = input.x_api_key {
        insert(&mut headers, "x-api-key", v);
    }
    if let Some(v) = input.goog_key {
        insert(&mut headers, "x-goog-api-key", v);
    }
    let _ = routing_token_from_headers(&headers);
});
