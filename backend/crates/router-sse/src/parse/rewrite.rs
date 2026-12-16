//! SSE data-field rewrite helpers (EncodeDataValue / ReplaceJSONData).

use super::event::{data_field_value, line_content, trim_left_space_tab};

/// Encode a JSON / text payload as SSE `data:` field value(s).
///
/// Normalizes `\r\n` / `\r` to `\n`, then prefixes every interior newline with
/// `data: ` (upstream `sse.EncodeDataValue`). Single-line payloads are returned
/// unchanged.
#[must_use]
pub fn encode_data_value(data: &[u8]) -> Vec<u8> {
    let normalized = normalize_cr_to_lf(data);
    if !normalized.contains(&b'\n') {
        return normalized;
    }
    let mut out = Vec::with_capacity(normalized.len() + 16);
    for (idx, chunk) in normalized.split(|&b| b == b'\n').enumerate() {
        if idx > 0 {
            out.extend_from_slice(b"\ndata: ");
        }
        out.extend_from_slice(chunk);
    }
    out
}

/// Normalize CR / CRLF to LF without index arithmetic (upstream
/// `bytes.ReplaceAll` pair; keeps cargo-mutants from looping on `+=`→`-=`).
fn normalize_cr_to_lf(data: &[u8]) -> Vec<u8> {
    if !data.contains(&b'\r') {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len());
    let mut iter = data.iter().copied().peekable();
    while let Some(byte) = iter.next() {
        if byte == b'\r' {
            // Collapse `\r\n` to a single `\n`; bare `\r` also becomes `\n`.
            if iter.peek() == Some(&b'\n') {
                let _ = iter.next();
            }
            out.push(b'\n');
        } else {
            out.push(byte);
        }
    }
    out
}

/// Replace all `data:` / bare `data` fields in an SSE event with `replacement`.
///
/// Keeps non-data lines (comments, `id:`, `event:`, …) and rewrites the data
/// payload via [`encode_data_value`], preserving the last data line's EOL style
/// (upstream `sse.ReplaceJSONData`). Earlier data lines are dropped (joined
/// rewrite lands on the final data field prefix).
///
/// Line walking uses [`slice::split_inclusive`] so cargo-mutants cannot turn
/// `idx + 1` / `pending +=` into an infinite loop.
#[must_use]
pub fn replace_json_data(event: &[u8], replacement: &[u8]) -> Vec<u8> {
    let lines: Vec<&[u8]> = event.split_inclusive(|&b| b == b'\n').collect();
    let mut last_data_idx = None;
    for (idx, line) in lines.iter().enumerate() {
        if data_field_value(line_content(line)).is_some() {
            last_data_idx = Some(idx);
        }
    }
    let Some(last_idx) = last_data_idx else {
        return event.to_vec();
    };

    let mut out = Vec::with_capacity(event.len().saturating_add(replacement.len()));
    for (idx, line) in lines.iter().enumerate() {
        let content = line_content(line);
        if data_field_value(content).is_some() {
            if idx != last_idx {
                continue;
            }
            let eol = &line[content.len()..];
            if content == b"data" {
                out.extend_from_slice(b"data: ");
            } else {
                let after_colon = &content[b"data:".len()..];
                let value = trim_left_space_tab(after_colon);
                // Prefix is `data:` plus any leading spaces/tabs before the value.
                let prefix = content.strip_suffix(value).unwrap_or(b"data: ");
                out.extend_from_slice(prefix);
            }
            out.extend_from_slice(&encode_data_value(replacement));
            out.extend_from_slice(eol);
        } else {
            out.extend_from_slice(line);
        }
    }
    out
}
