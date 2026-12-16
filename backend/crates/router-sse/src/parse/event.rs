//! SSE event parsing and data-field helpers.

use super::frame::ParsedSseEvent;

/// Parse a single SSE event, keeping only the first `data:` line (TrimSpace).
///
/// Legacy helper retained for single-line callers. JSON stream consumers should
/// prefer [`parse_json_event`] (upstream #3296). Does not mutate `event`.
pub fn parse_event(event: &[u8]) -> ParsedSseEvent {
    parse_event_inner(event, false)
}

/// Parse a single SSE event, joining every `data:` / bare `data` field with `\n`.
///
/// Strips at most one leading U+0020 per `data:` value (SSE field rule). Used
/// by usage telemetry and as the base for [`parse_json_event`] (upstream #3214 /
/// #3296). Does not mutate `event`.
pub fn parse_event_with_multiline_data(event: &[u8]) -> ParsedSseEvent {
    parse_event_inner(event, true)
}

/// Parse a provider JSON SSE event: join multiline `data:` fields, then
/// ASCII-TrimSpace the payload (upstream `sse.ParseJSONEvent`).
///
/// Does not mutate `event`.
pub fn parse_json_event(event: &[u8]) -> ParsedSseEvent {
    let mut parsed = parse_event_with_multiline_data(event);
    if let Some(data) = parsed.data.as_mut() {
        let trimmed = trim_ascii_space(data.as_bytes());
        *data = String::from_utf8_lossy(trimmed).into_owned();
    }
    parsed
}

pub(super) fn line_content(line: &[u8]) -> &[u8] {
    let without_lf = line.strip_suffix(b"\n").unwrap_or(line);
    trim_right_cr(without_lf)
}

pub(super) fn trim_left_space_tab(value: &[u8]) -> &[u8] {
    let start = value
        .iter()
        .position(|&b| b != b' ' && b != b'\t')
        .unwrap_or(value.len());
    &value[start..]
}

/// Extract the SSE data-field value from a line, if it is a data field.
///
/// Accepts bare `data` (empty value) and `data:` with at most one leading
/// U+0020 stripped (upstream `dataValue`).
pub(super) fn data_field_value(line: &[u8]) -> Option<&[u8]> {
    if line == b"data" {
        return Some(b"");
    }
    let value = line.strip_prefix(b"data:")?;
    Some(value.strip_prefix(b" ").unwrap_or(value))
}

fn parse_event_inner(event: &[u8], multiline_data: bool) -> ParsedSseEvent {
    let mut event_type = String::new();
    let mut data: Option<Vec<u8>> = None;

    // Iterate lines via `split` (no index ±1) so cargo-mutants cannot turn the
    // scanner into an infinite loop by flipping `idx + 1`.
    for raw_line in event.split(|&b| b == b'\n') {
        let line = trim_right_cr(raw_line);

        if let Some(value) = line.strip_prefix(b"event:") {
            event_type = String::from_utf8_lossy(trim_ascii_space(value)).into_owned();
            continue;
        }
        let Some(value) = data_field_value(line) else {
            continue;
        };
        if multiline_data {
            match &mut data {
                None => data = Some(value.to_vec()),
                Some(existing) => {
                    existing.push(b'\n');
                    existing.extend_from_slice(value);
                }
            }
        } else if data.is_none() {
            // First-line-only path still TrimSpaces the value (legacy ParseEvent).
            data = Some(trim_ascii_space(value).to_vec());
        }
    }

    ParsedSseEvent {
        event_type,
        data: data.map(|d| String::from_utf8_lossy(&d).into_owned()),
    }
}

fn trim_right_cr(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// Trim leading/trailing ASCII whitespace (parity with Go `bytes.TrimSpace` for
/// the ASCII SSE payloads we account for).
fn trim_ascii_space(value: &[u8]) -> &[u8] {
    let start = value
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |i| i + 1);
    &value[start..end]
}
