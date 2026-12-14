//! Fuzz OpenAI schema strictify / close against arbitrary JSON.

#![no_main]

use libfuzzer_sys::fuzz_target;
use router_translate::{close_openai_schema_objects, strictify_openai_schema};

fuzz_target!(|data: &[u8]| {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(data) else {
        return;
    };
    let _ = strictify_openai_schema(&value);
    let _ = close_openai_schema_objects(&value);
});
