//! SSE frame / comment / done encoders.

use bytes::Bytes;

/// Encode an SSE frame (`event` + `data`) with `\n\n` terminator.
pub fn encode_frame(event: Option<&str>, data: &str) -> Bytes {
    let mut out = String::new();
    if let Some(event) = event {
        out.push_str("event: ");
        out.push_str(event);
        out.push('\n');
    }
    if data.is_empty() {
        out.push_str("data:\n");
    } else {
        for line in data.split('\n') {
            out.push_str("data: ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push('\n');
    Bytes::from(out)
}

/// Encode a comment-only keepalive frame.
pub fn encode_comment(comment: &str) -> Bytes {
    Bytes::from(format!(": {comment}\n\n"))
}

/// Encode the OpenAI stream terminator.
pub fn encode_done() -> Bytes {
    Bytes::from_static(b"data: [DONE]\n\n")
}
