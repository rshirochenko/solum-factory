//! JSON-body detection and SSE field-value helpers.

use super::frame::parse_frame;

/// Strip a single optional leading U+0020 per the SSE field-value rule.
///
/// Using [`str::trim_start`] would drop *all* Unicode whitespace and break
/// values that intentionally begin with spaces (encode↔parse round-trip).
pub fn sse_field_value(value: &str) -> &str {
    value.strip_prefix(' ').unwrap_or(value)
}

pub(super) fn trim_trailing_newlines(buf: &[u8]) -> &[u8] {
    let mut end = buf.len();
    while end > 0 && (buf[end - 1] == b'\n' || buf[end - 1] == b'\r') {
        end -= 1;
    }
    &buf[..end]
}

pub(super) fn looks_complete_json(s: &str) -> bool {
    let s = s.trim();
    (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('[') && s.ends_with(']'))
}

/// True when `body` looks like a JSON value after ASCII leading whitespace.
///
/// Mirrors upstream `sse.StartsJSONBody` (`weave-os/router@1e124eb3e6c7` /
/// #3313): used to stop SSE scanning / keepalives when a native JSON body
/// begins, and to prefer JSON usage extraction over SSE framing.
#[must_use]
pub fn starts_json_body(body: &[u8]) -> bool {
    let trimmed = trim_ascii_left(body);
    matches!(trimmed.first(), Some(b'{' | b'['))
}

fn trim_ascii_left(body: &[u8]) -> &[u8] {
    let start = body
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .unwrap_or(body.len());
    &body[start..]
}

/// Missing SSE record delimiter to append for a complete trailing payload.
///
/// Upstream `StreamTerminalObserver.acceptTail` delivers only the delimiter
/// the client still needs (`\n\n`, `\n`, or `\r\n` completion). Returns `None`
/// when the buffer is empty or the tail is not a complete payload.
#[must_use]
pub fn missing_tail_delimiter(rest: &[u8]) -> Option<&'static [u8]> {
    if rest.is_empty() {
        return None;
    }
    let trimmed = trim_trailing_newlines(rest);
    if trimmed.is_empty() {
        return None;
    }
    let Ok(frame) = parse_frame(trimmed) else {
        return None;
    };
    if !(frame.is_done() || looks_complete_json(frame.data.trim())) {
        return None;
    }
    if rest.ends_with(b"\r\n") {
        Some(b"\r\n")
    } else if rest.ends_with(b"\n") {
        Some(b"\n")
    } else if rest.ends_with(b"\r") {
        Some(b"\n\r\n")
    } else {
        Some(b"\n\n")
    }
}
