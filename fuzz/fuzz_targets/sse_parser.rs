//! Fuzz incremental SSE parsing across arbitrary chunk boundaries.

#![no_main]

use libfuzzer_sys::fuzz_target;
use router_sse::SseParser;

fuzz_target!(|data: &[u8]| {
    // Interpret input as a sequence of length-prefixed chunks when possible;
    // otherwise push the whole buffer as one chunk.
    let mut parser = SseParser::new();
    if data.len() >= 2 {
        let mut i = 0;
        while i + 1 < data.len() {
            let len = usize::from(data[i]) + 1;
            i += 1;
            let end = (i + len).min(data.len());
            let _ = parser.push(&data[i..end]);
            i = end;
        }
        if i < data.len() {
            let _ = parser.push(&data[i..]);
        }
    } else {
        let _ = parser.push(data);
    }
    let _ = parser.finish();
    let _ = parser.pending_len();
    parser.reset();
});
