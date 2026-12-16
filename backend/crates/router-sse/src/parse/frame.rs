//! SSE frame types and incremental chunk-boundary-safe parser.

use bytes::Bytes;

use crate::error::SseError;

use super::json_body::{looks_complete_json, sse_field_value, trim_trailing_newlines};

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

pub(super) fn parse_frame(raw: &[u8]) -> Result<SseFrame, SseError> {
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
