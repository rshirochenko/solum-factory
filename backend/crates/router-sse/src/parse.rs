//! Chunk-boundary-safe SSE frame parser.
//!
//! Also exposes Go-parity helpers:
//! - [`parse_event`] — first `data:` line only (legacy / single-line callers)
//! - [`parse_event_with_multiline_data`] — join all `data:` / bare `data` fields
//! - [`parse_json_event`] — multiline join + ASCII TrimSpace (upstream
//!   `ParseJSONEvent`, #3296) for JSON stream consumers and rewrites
//! - [`encode_data_value`] / [`replace_json_data`] — frame rewritten JSON while
//!   preserving non-data lines (upstream `EncodeDataValue` / `ReplaceJSONData`)

use bytes::Bytes;

use crate::error::SseError;

/// One complete SSE frame (event + data lines joined per the SSE spec).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    /// Optional `event:` field.
    pub event: Option<String>,
    /// Joined `data:` lines (`\n`-separated when multi-line).
    pub data: String,
    /// Comment lines (`:` …) in order.
    pub comments: Vec<String>,
    /// Raw frame bytes without the trailing blank-line delimiter.
    pub raw: Bytes,
}

/// Result of [`parse_event`] / [`parse_event_with_multiline_data`] /
/// [`parse_json_event`].
///
/// Mirrors upstream Go SSE parse return values: empty `event_type` when no
/// `event:` field; `data == None` when no `data` / `data:` field was present.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedSseEvent {
    pub event_type: String,
    pub data: Option<String>,
}

impl SseFrame {
    /// Whether this frame is the OpenAI stream terminator `data: [DONE]`.
    pub fn is_done(&self) -> bool {
        self.data.trim() == "[DONE]"
    }

    /// Whether the frame is comment-only (keepalive / padding).
    pub fn is_comment_only(&self) -> bool {
        self.event.is_none() && self.data.is_empty() && !self.comments.is_empty()
    }
}

/// Incremental SSE parser that tolerates `\n` / `\r\n`, split frames, and
/// incomplete UTF-8 across TCP chunks.
#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
}

impl SseParser {
    /// Create an empty parser.
    pub fn new() -> Self {
        Self::default()
    }

    /// Push a TCP/HTTP body chunk and return any complete frames.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseFrame>, SseError> {
        self.buf.extend_from_slice(chunk);
        let mut frames = Vec::new();
        while let Some((frame_end, consumed)) = split_next(&self.buf) {
            let frame = parse_frame(&self.buf[..frame_end])?;
            frames.push(frame);
            self.buf.drain(..consumed);
        }
        Ok(frames)
    }

    /// Flush a trailing incomplete frame at clean EOF when it already holds a
    /// complete payload (e.g. final `[DONE]` without a blank line).
    pub fn finish(&mut self) -> Result<Option<SseFrame>, SseError> {
        if self.buf.is_empty() {
            return Ok(None);
        }
        let trimmed = trim_trailing_newlines(&self.buf);
        if trimmed.is_empty() {
            self.buf.clear();
            return Ok(None);
        }
        let frame = parse_frame(trimmed)?;
        if frame.is_done() || looks_complete_json(frame.data.trim()) {
            self.buf.clear();
            Ok(Some(frame))
        } else {
            Ok(None)
        }
    }

    /// Bytes still buffered (incomplete frame).
    pub fn pending_len(&self) -> usize {
        self.buf.len()
    }

    /// Clear buffered state (e.g. after an oversized frame).
    pub fn reset(&mut self) {
        self.buf.clear();
    }
}

/// Split the next complete SSE record from `buf`.
///
/// Returns `(event_bytes, consumed)` where `event_bytes` excludes the trailing
/// blank-line delimiter and `consumed` includes it. Mirrors upstream Go
/// `sse.SplitNext`.
pub fn split_next_event(buf: &[u8]) -> Option<(&[u8], usize)> {
    let (frame_end, consumed) = split_next(buf)?;
    Some((&buf[..frame_end], consumed))
}

/// Split the next SSE record. Returns `(frame_end, consumed)` where
/// `buf[..frame_end]` is the frame body and `consumed` includes the blank line.
fn split_next(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < buf.len() {
        let rest = &buf[i..];
        let offset = rest.iter().position(|&b| b == b'\n')?;
        i += offset;
        // `\n\n`
        if i + 1 < buf.len() && buf[i + 1] == b'\n' {
            return Some((i, i + 2));
        }
        // `\r\n\r\n`
        if i > 0
            && buf[i - 1] == b'\r'
            && i + 2 < buf.len()
            && buf[i + 1] == b'\r'
            && buf[i + 2] == b'\n'
        {
            return Some((i - 1, i + 3));
        }
        i += 1;
    }
    None
}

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

fn line_content(line: &[u8]) -> &[u8] {
    let without_lf = line.strip_suffix(b"\n").unwrap_or(line);
    trim_right_cr(without_lf)
}

fn trim_left_space_tab(value: &[u8]) -> &[u8] {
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
fn data_field_value(line: &[u8]) -> Option<&[u8]> {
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

fn parse_frame(raw: &[u8]) -> Result<SseFrame, SseError> {
    let text = std::str::from_utf8(raw)
        .map_err(|err| SseError::Parse(format!("invalid utf-8 in sse frame: {err}")))?;

    let mut event = None;
    let mut data_parts: Vec<String> = Vec::new();
    let mut comments = Vec::new();

    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix(':') {
            // SSE: at most one leading U+0020 after the field name / colon.
            comments.push(sse_field_value(rest).to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            event = Some(sse_field_value(rest).to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            data_parts.push(sse_field_value(rest).to_string());
            continue;
        }
        // `id:` / `retry:` ignored for MVP.
        if line.starts_with("id:") || line.starts_with("retry:") {
            continue;
        }
    }

    Ok(SseFrame {
        event,
        data: data_parts.join("\n"),
        comments,
        raw: Bytes::copy_from_slice(raw),
    })
}

/// Strip a single optional leading U+0020 per the SSE field-value rule.
///
/// Using [`str::trim_start`] would drop *all* Unicode whitespace and break
/// values that intentionally begin with spaces (encode↔parse round-trip).
pub fn sse_field_value(value: &str) -> &str {
    value.strip_prefix(' ').unwrap_or(value)
}

fn trim_trailing_newlines(buf: &[u8]) -> &[u8] {
    let mut end = buf.len();
    while end > 0 && (buf[end - 1] == b'\n' || buf[end - 1] == b'\r') {
        end -= 1;
    }
    &buf[..end]
}

fn looks_complete_json(s: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lf_and_crlf_frames() {
        let mut p = SseParser::new();
        let frames = p
            .push(b"event: message_start\ndata: {\"a\":1}\n\n")
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].event.as_deref(), Some("message_start"));
        assert_eq!(frames[0].data, "{\"a\":1}");

        let frames = p.push(b"data: hello\r\n\r\ndata: [DONE]\r\n\r\n").unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].data, "hello");
        assert!(frames[1].is_done());
    }

    #[test]
    fn splits_across_chunk_boundaries() {
        let mut p = SseParser::new();
        assert!(p.push(b"data: hel").unwrap().is_empty());
        assert!(p.push(b"lo\n").unwrap().is_empty());
        let frames = p.push(b"\ndata: [DO").unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "hello");
        let frames = p.push(b"NE]\n\n").unwrap();
        assert_eq!(frames.len(), 1);
        assert!(frames[0].is_done());
    }

    #[test]
    fn joins_multiline_data() {
        let mut p = SseParser::new();
        let frames = p.push(b"data: {\"a\":\ndata: 1}\n\n").unwrap();
        assert_eq!(frames[0].data, "{\"a\":\n1}");
    }

    #[test]
    fn preserves_comments() {
        let mut p = SseParser::new();
        let frames = p.push(b": keepalive\n\n").unwrap();
        assert!(frames[0].is_comment_only());
        assert_eq!(frames[0].comments, vec!["keepalive".to_string()]);
    }

    #[test]
    fn strips_only_one_leading_space_on_fields() {
        // proptest: encode(" ") / comment " " must round-trip (SSE strips one U+0020 only).
        let bytes = encode_frame(Some(" "), "");
        let mut p = SseParser::new();
        let frames = p.push(&bytes).unwrap();
        assert_eq!(frames[0].event.as_deref(), Some(" "));
        assert_eq!(frames[0].data, "");

        let comment_bytes = encode_comment(" ");
        let frames = p.push(&comment_bytes).unwrap();
        assert_eq!(frames[0].comments, vec![" ".to_string()]);
    }

    #[test]
    fn utf8_split_across_chunks() {
        let mut p = SseParser::new();
        // "é" is c3 a9
        assert!(p.push(b"data: caf\xc3").unwrap().is_empty());
        let frames = p.push(b"\xa9\n\n").unwrap();
        assert_eq!(frames[0].data, "café");
    }

    #[test]
    fn finish_accepts_done_without_blank_line() {
        let mut p = SseParser::new();
        assert!(p.push(b"data: [DONE]").unwrap().is_empty());
        let frame = p.finish().unwrap().expect("done");
        assert!(frame.is_done());
    }

    #[test]
    fn finish_accepts_complete_json_without_blank_line() {
        // `[DONE]` also matches looks_complete_json (`[...]`), so ||→&& survives on DONE alone.
        // A bare object is is_done=false and looks_complete_json=true — kills that mutant.
        let mut p = SseParser::new();
        assert!(p
            .push(b"data: {\"type\":\"message_stop\"}")
            .unwrap()
            .is_empty());
        let frame = p.finish().unwrap().expect("json frame");
        assert!(!frame.is_done());
        assert_eq!(frame.data, "{\"type\":\"message_stop\"}");
    }

    #[test]
    fn finish_holds_incomplete_payload() {
        let mut p = SseParser::new();
        assert!(p.push(b"data: not-json-yet").unwrap().is_empty());
        assert!(p.finish().unwrap().is_none());
        assert!(p.pending_len() > 1);
        p.reset();
        assert_eq!(p.pending_len(), 0);
    }

    #[test]
    fn finish_holds_incomplete_json_object_and_array() {
        // Opening brace/bracket without a matching close must not look complete
        // (kills looks_complete_json brace mutants that treat any `{`/`[` as done).
        let mut obj = SseParser::new();
        assert!(obj.push(b"data: {\"type\":\"partial\"").unwrap().is_empty());
        assert!(obj.finish().unwrap().is_none());
        assert!(obj.pending_len() > 0);

        let mut arr = SseParser::new();
        assert!(arr.push(b"data: [1,2").unwrap().is_empty());
        assert!(arr.finish().unwrap().is_none());
        assert!(arr.pending_len() > 0);

        // Balanced braces finish as complete JSON.
        let mut done = SseParser::new();
        assert!(done.push(b"data: {\"ok\":true}").unwrap().is_empty());
        let frame = done.finish().unwrap().expect("complete object");
        assert_eq!(frame.data, "{\"ok\":true}");
    }

    #[test]
    fn is_done_and_comment_only_are_exclusive() {
        let mut p = SseParser::new();
        let done = p.push(b"data: [DONE]\n\n").unwrap();
        assert!(done[0].is_done());
        assert!(!done[0].is_comment_only());

        let comment = p.push(b": ping\n\n").unwrap();
        assert!(comment[0].is_comment_only());
        assert!(!comment[0].is_done());

        // Comments plus data must not count as comment-only (kills && → ||).
        let mixed = p.push(b": note\ndata: hello\n\n").unwrap();
        assert!(!mixed[0].is_comment_only());
        assert_eq!(mixed[0].data, "hello");
        assert_eq!(mixed[0].comments, vec!["note".to_string()]);

        // Event with empty data and comments is still not comment-only.
        let evented = p.push(b": note\nevent: ping\ndata:\n\n").unwrap();
        // data: with empty value yields empty data string; event is set.
        assert!(evented[0].event.is_some());
        assert!(!evented[0].is_comment_only());
    }

    #[test]
    fn encode_roundtrip_event() {
        let bytes = encode_frame(Some("message_stop"), "{\"type\":\"message_stop\"}");
        let mut p = SseParser::new();
        let frames = p.push(&bytes).unwrap();
        assert_eq!(frames[0].event.as_deref(), Some("message_stop"));
        assert_eq!(frames[0].data, "{\"type\":\"message_stop\"}");
    }

    #[test]
    fn field_value_strips_only_one_leading_space() {
        assert_eq!(sse_field_value(" hello"), "hello");
        assert_eq!(sse_field_value("  hello"), " hello");
        assert_eq!(sse_field_value("\thello"), "\thello");
        // Former bug: trim_start() collapsed both spaces on event/comment lines.
        let mut p = SseParser::new();
        let frames = p.push(b"event:  spaced\n:  pad\ndata:  x\n\n").unwrap();
        assert_eq!(frames[0].event.as_deref(), Some(" spaced"));
        assert_eq!(frames[0].comments, vec![" pad".to_string()]);
        assert_eq!(frames[0].data, " x");
    }

    #[test]
    fn parse_json_event_extracts_event_type_and_data() {
        let parsed = parse_json_event(b"event: content_block_delta\ndata: {\"type\":\"text\"}");
        assert_eq!(parsed.event_type, "content_block_delta");
        assert_eq!(parsed.data.as_deref(), Some("{\"type\":\"text\"}"));
    }

    #[test]
    fn parse_json_event_no_event_line_leaves_event_type_empty() {
        let parsed = parse_json_event(b"data: {\"ok\":true}");
        assert!(parsed.event_type.is_empty());
        assert_eq!(parsed.data.as_deref(), Some("{\"ok\":true}"));
    }

    #[test]
    fn parse_event_multiline_data_returns_only_first_line() {
        // Legacy first-line-only helper still pins the documented behavior.
        let parsed = parse_event(b"event: message\ndata: first-line\ndata: second-line");
        assert_eq!(parsed.event_type, "message");
        assert_eq!(parsed.data.as_deref(), Some("first-line"));
    }

    #[test]
    fn parse_json_event_joins_multiline_data_and_trims() {
        let parsed = parse_json_event(
            b"event: message\r\ndata: {\"type\":\"message\",\r\ndata: \"index\":1}",
        );
        assert_eq!(parsed.event_type, "message");
        assert_eq!(
            parsed.data.as_deref(),
            Some("{\"type\":\"message\",\n\"index\":1}")
        );
    }

    #[test]
    fn parse_event_with_multiline_data_joins_fields_without_changing_event() {
        const RAW: &str = "event: usage\r\ndata: first\r\ndata:\r\n: comment\r\ndata:  last ";
        let event = RAW.as_bytes();
        let parsed = parse_event_with_multiline_data(event);
        assert_eq!(parsed.event_type, "usage");
        assert_eq!(parsed.data.as_deref(), Some("first\n\n last "));
        assert_eq!(std::str::from_utf8(event).unwrap(), RAW);
    }

    #[test]
    fn parse_event_with_multiline_data_accepts_bare_data_field() {
        const RAW: &str = "data: first\ndata\ndata: last";
        let parsed = parse_event_with_multiline_data(RAW.as_bytes());
        assert_eq!(parsed.data.as_deref(), Some("first\n\nlast"));
    }

    #[test]
    fn parse_json_event_ignores_carriage_return_at_line_end() {
        let parsed = parse_json_event(b"event: message\r\ndata: {}\r");
        assert_eq!(parsed.event_type, "message");
        assert_eq!(parsed.data.as_deref(), Some("{}"));
    }

    #[test]
    fn parse_json_event_empty_event_returns_empty_values() {
        let parsed = parse_json_event(&[]);
        assert!(parsed.event_type.is_empty());
        assert!(parsed.data.is_none());
    }

    #[test]
    fn replace_json_data_rewrites_joined_fields() {
        const RAW: &str = ": data: ignored\r\ndata: old\r\nid: 2\r\ndata\r\nevent: end\r\n\r\n";
        const REPLACEMENT: &str = "{\n  \"ok\":true}";
        let got = replace_json_data(RAW.as_bytes(), REPLACEMENT.as_bytes());
        assert_eq!(
            std::str::from_utf8(&got).unwrap(),
            ": data: ignored\r\nid: 2\r\ndata: {\ndata:   \"ok\":true}\r\nevent: end\r\n\r\n"
        );
        assert_eq!(
            std::str::from_utf8(&replace_json_data(b"data:\t old\n\n", b"new")).unwrap(),
            "data:\t new\n\n"
        );
    }

    #[test]
    fn encode_data_value_prefixes_every_line_ending() {
        assert_eq!(
            std::str::from_utf8(&encode_data_value(b"{\r\"n\":\r\n1\n}")).unwrap(),
            "{\ndata: \"n\":\ndata: 1\ndata: }"
        );
    }

    #[test]
    fn encode_data_value_collapses_crlf_to_one_newline() {
        // `\r\n` must become a single LF (not two). Distinguishes bare-CR vs CRLF.
        assert_eq!(
            std::str::from_utf8(&encode_data_value(b"a\r\nb")).unwrap(),
            "a\ndata: b"
        );
        assert_eq!(
            std::str::from_utf8(&encode_data_value(b"a\rb")).unwrap(),
            "a\ndata: b"
        );
        // CR then CRLF → two newlines.
        assert_eq!(
            std::str::from_utf8(&encode_data_value(b"a\r\r\nb")).unwrap(),
            "a\ndata: \ndata: b"
        );
    }

    #[test]
    fn encode_data_value_trailing_cr_becomes_newline_prefix() {
        // Trailing bare CR must normalize (kills peek/bound mutants that only
        // fire when `\r` is the final byte).
        assert_eq!(
            std::str::from_utf8(&encode_data_value(b"ok\r")).unwrap(),
            "ok\ndata: "
        );
        assert_eq!(
            std::str::from_utf8(&encode_data_value(b"ok\r\n")).unwrap(),
            "ok\ndata: "
        );
        assert_eq!(encode_data_value(b"single"), b"single");
    }

    #[test]
    fn split_next_event_returns_frame_without_blank_line() {
        let buf = b"data: {\"a\":1}\n\ndata: next\n\n";
        let (event, consumed) = split_next_event(buf).expect("first event");
        assert_eq!(event, b"data: {\"a\":1}");
        assert_eq!(consumed, b"data: {\"a\":1}\n\n".len());
        let (event2, consumed2) = split_next_event(&buf[consumed..]).expect("second");
        assert_eq!(event2, b"data: next");
        assert_eq!(consumed2, b"data: next\n\n".len());
        assert!(split_next_event(&buf[consumed + consumed2..]).is_none());
        assert!(split_next_event(b"data: incomplete").is_none());
        assert!(split_next_event(b"").is_none());
    }

    #[test]
    fn split_next_event_handles_crlf_delimiter() {
        let buf = b"event: usage\r\ndata: {}\r\n\r\n";
        let (event, consumed) = split_next_event(buf).expect("crlf event");
        assert_eq!(event, b"event: usage\r\ndata: {}");
        assert_eq!(consumed, buf.len());
        let parsed = parse_event_with_multiline_data(event);
        assert_eq!(parsed.event_type, "usage");
        assert_eq!(parsed.data.as_deref(), Some("{}"));
    }

    #[test]
    fn starts_json_body_trims_ascii_whitespace() {
        assert!(starts_json_body(b"{\"a\":1}"));
        assert!(starts_json_body(b"\n\t [1]"));
        assert!(!starts_json_body(b""));
        assert!(!starts_json_body(b"data: {}"));
        assert!(!starts_json_body(b": keepalive\n"));
    }

    #[test]
    fn missing_tail_delimiter_for_complete_records() {
        assert_eq!(missing_tail_delimiter(b"data: [DONE]"), Some(&b"\n\n"[..]));
        assert_eq!(missing_tail_delimiter(b"data: [DONE]\n"), Some(&b"\n"[..]));
        assert_eq!(
            missing_tail_delimiter(b"data: [DONE]\r\n"),
            Some(&b"\r\n"[..])
        );
        // Already ends with `\n` (even `\n\n`) → upstream still returns `\n`.
        assert_eq!(
            missing_tail_delimiter(b"data: [DONE]\n\n"),
            Some(&b"\n"[..])
        );
        assert!(missing_tail_delimiter(b"data: {\"partial\"").is_none());
        assert!(missing_tail_delimiter(b"").is_none());
        // Complete JSON that is not `[DONE]` — kills `||`→`&&` on
        // `is_done() || looks_complete_json(...)` (needs either arm).
        assert_eq!(
            missing_tail_delimiter(b"data: {\"type\":\"message_stop\"}"),
            Some(&b"\n\n"[..])
        );
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    /// Bound: three concrete SSE field shapes (no / one / two leading spaces).
    /// Symbolic choice among them — proves only one U+0020 is stripped
    /// (`trim_start` would collapse two spaces). Unwind 8 for `strip_prefix`.
    #[kani::proof]
    #[kani::unwind(8)]
    fn sse_field_value_strips_at_most_one_space() {
        let kind: u8 = kani::any();
        kani::assume(kind < 3);
        let (value, expected) = match kind {
            0 => ("hello", "hello"),
            1 => (" hello", "hello"),
            _ => ("  hello", " hello"),
        };
        assert_eq!(sse_field_value(value), expected);
    }
}
