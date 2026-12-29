//! Incremental usage extraction from provider response bodies / SSE streams.
//!
//! Mirrors the Solum subset of upstream `internal/telemetry.UsageExtractor`
//! needed for OpenAI-compatible accounting across non-stream JSON, single-line
//! SSE, and multiline SSE (`data:` joins) — Cloudflare/PostHog only (no OTEL).

use std::borrow::Cow;

use serde_json::Value;

use router_sse::{parse_json_event, split_next_event, starts_json_body};

/// Provider family used to select usage JSON shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageProvider {
    /// OpenAI Chat Completions / Responses-compatible `usage` object.
    OpenAi,
}

/// Accumulates token usage while consuming upstream response bytes.
#[derive(Debug, Clone)]
pub struct UsageExtractor {
    provider: UsageProvider,
    leftover: Vec<u8>,
    input_tokens: u64,
    output_tokens: u64,
    /// Cache-read tokens (`prompt_tokens_details.cached_tokens`).
    cached_tokens: u64,
    present: bool,
}

impl Default for UsageExtractor {
    fn default() -> Self {
        Self::new_openai()
    }
}

impl UsageExtractor {
    /// Create an extractor for an OpenAI-compatible upstream.
    #[must_use]
    pub fn new_openai() -> Self {
        Self::new(UsageProvider::OpenAi)
    }

    /// Create an extractor for `provider` (currently OpenAI-compatible only).
    #[must_use]
    pub fn new(provider: UsageProvider) -> Self {
        Self {
            provider,
            leftover: Vec::new(),
            input_tokens: 0,
            output_tokens: 0,
            cached_tokens: 0,
            present: false,
        }
    }

    /// Push a response body / SSE chunk and update observed usage.
    pub fn consume(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        self.leftover.extend_from_slice(chunk);
        self.scan_buffer();
    }

    /// `(input, output)` tokens last observed (0 when none).
    #[must_use]
    pub fn tokens(&self) -> (u64, u64) {
        let view = self.with_pending_sse();
        (view.input_tokens, view.output_tokens)
    }

    /// `(cache_write, cache_read)` tokens. Write is always 0 for OpenAI
    /// `cached_tokens` (read-only); matches upstream `CacheTokens`.
    #[must_use]
    pub fn cache_tokens(&self) -> (u64, u64) {
        let view = self.with_pending_sse();
        (0, view.cached_tokens)
    }

    /// Whether any usage object has been observed.
    #[must_use]
    pub fn present(&self) -> bool {
        self.with_pending_sse().present
    }

    fn scan_buffer(&mut self) {
        let buf = std::mem::take(&mut self.leftover);
        // Scan complete SSE frames first; stop when leftover begins a native JSON
        // body (upstream #3318 — keepalives / metadata must not skip SSE scan).
        let mut rest = buf.as_slice();
        while !starts_json_body(rest) {
            let Some((event, consumed)) = split_next_event(rest) else {
                break;
            };
            debug_assert!(consumed > 0, "split_next_event must make progress");
            let parsed = parse_json_event(event);
            rest = &rest[consumed..];
            let Some(payload) = parsed.data else {
                continue;
            };
            if payload.is_empty() {
                continue;
            }
            self.extract_openai_sse(payload.as_bytes());
        }
        self.leftover = rest.to_vec();
        if starts_json_body(&self.leftover) {
            self.try_extract_from_json();
        }
    }

    /// Peek token usage from a complete `data:` payload still waiting for `\n\n`
    /// (upstream `withPendingSSE`); does not mutate committed extractor state.
    fn with_pending_sse(&self) -> Cow<'_, UsageExtractor> {
        // Split early-returns (not `||`) so cargo-mutants cannot collapse the
        // empty / JSON-body / empty-payload / invalid-JSON guards into one `&&`.
        if self.leftover.is_empty() {
            return Cow::Borrowed(self);
        }
        if starts_json_body(&self.leftover) {
            return Cow::Borrowed(self);
        }
        let parsed = parse_json_event(&self.leftover);
        let Some(payload) = parsed.data.filter(|p| !p.is_empty()) else {
            return Cow::Borrowed(self);
        };
        if serde_json::from_str::<Value>(&payload).is_err() {
            return Cow::Borrowed(self);
        }
        let mut view = self.clone();
        view.extract_openai_sse(payload.as_bytes());
        Cow::Owned(view)
    }

    fn extract_openai_sse(&mut self, data: &[u8]) {
        let trimmed = trim_ascii(data);
        if trimmed == b"[DONE]" {
            return;
        }
        self.merge_openai_usage(trimmed);
    }

    fn try_extract_from_json(&mut self) {
        if self.leftover.is_empty() {
            return;
        }
        let snapshot = self.leftover.clone();
        self.merge_openai_usage(&snapshot);
    }

    fn merge_openai_usage(&mut self, body: &[u8]) {
        if self.provider != UsageProvider::OpenAi {
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return;
        };
        let Some(usage) = value
            .get("usage")
            .or_else(|| value.pointer("/response/usage"))
        else {
            return;
        };
        if !usage.is_object() {
            return;
        }

        let input = usage
            .get("prompt_tokens")
            .or_else(|| usage.get("input_tokens"))
            .and_then(Value::as_u64);
        let output = usage
            .get("completion_tokens")
            .or_else(|| usage.get("output_tokens"))
            .and_then(Value::as_u64);
        let cached = openai_cached_tokens(usage);

        if input.is_none() && output.is_none() && cached == 0 {
            return;
        }

        self.present = true;
        if let Some(v) = input {
            self.input_tokens = v;
        }
        if let Some(v) = output {
            self.output_tokens = v;
        }
        if cached > 0 {
            self.cached_tokens = cached;
        }
    }
}

fn openai_cached_tokens(usage: &Value) -> u64 {
    for key in ["prompt_tokens_details", "input_tokens_details"] {
        if let Some(cached) = usage
            .get(key)
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
        {
            return cached;
        }
    }
    0
}

fn trim_ascii(value: &[u8]) -> &[u8] {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_accounting_across_response_framing() {
        const USAGE: &str = r#"{"usage":{"prompt_tokens":100,"completion_tokens":30,"prompt_tokens_details":{"cached_tokens":80}}}"#;
        let cases = [
            ("non-stream control", USAGE.to_string()),
            (
                "single-line stream control",
                format!("data: {USAGE}\n\n"),
            ),
            (
                "multi-line stream",
                "data: {\ndata: \"usage\":{\"prompt_tokens\":100,\"completion_tokens\":30,\"prompt_tokens_details\":{\"cached_tokens\":80}}}\n\n"
                    .to_string(),
            ),
        ];
        for (name, body) in cases {
            let mut extractor = UsageExtractor::new_openai();
            assert!(!extractor.present(), "{name}: empty extractor");
            extractor.consume(body.as_bytes());
            let (input, output) = extractor.tokens();
            let (_, cached) = extractor.cache_tokens();
            assert!(extractor.present(), "{name}: usage must be present");
            assert_eq!(
                (input, output, cached),
                (100, 30, 80),
                "{name}: unexpected token accounting"
            );
        }
    }

    #[test]
    fn empty_usage_object_is_not_present() {
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(br#"{"usage":{}}"#);
        assert!(!extractor.present());
        assert_eq!(extractor.tokens(), (0, 0));
        assert_eq!(extractor.cache_tokens(), (0, 0));
    }

    #[test]
    fn prompt_tokens_alone_count_without_completion_or_cache() {
        // Kills `input.is_none() && output.is_none()` → `||` early-return mutants.
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(br#"{"usage":{"prompt_tokens":7}}"#);
        assert!(extractor.present());
        assert_eq!(extractor.tokens(), (7, 0));
        assert_eq!(extractor.cache_tokens(), (0, 0));
    }

    #[test]
    fn completion_tokens_alone_count_without_prompt_or_cache() {
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(br#"{"usage":{"completion_tokens":4}}"#);
        assert!(extractor.present());
        assert_eq!(extractor.tokens(), (0, 4));
    }

    #[test]
    fn zero_cached_tokens_do_not_clear_prior_cache_read() {
        // Kills `cached > 0` → `>= 0` (would overwrite a prior non-zero cache).
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(
            br#"data: {"usage":{"prompt_tokens":10,"completion_tokens":1,"prompt_tokens_details":{"cached_tokens":80}}}

data: {"usage":{"prompt_tokens":11,"completion_tokens":2,"prompt_tokens_details":{"cached_tokens":0}}}

"#,
        );
        assert_eq!(extractor.tokens(), (11, 2));
        assert_eq!(extractor.cache_tokens(), (0, 80));
    }

    #[test]
    fn chunked_sse_frames_still_account() {
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(b"data: {\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":1}}\n");
        assert!(
            extractor.present(),
            "complete data JSON in a pending frame is visible via peek (#3318)"
        );
        assert_eq!(extractor.tokens(), (3, 1));
        extractor.consume(b"\ndata: {\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2}}\n\n");
        assert!(extractor.present());
        assert_eq!(extractor.tokens(), (9, 2));
    }

    #[test]
    fn leading_whitespace_json_body_accounts_before_sse_scan() {
        // Upstream #3313 StartsJSONBody early path.
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(
            b"\n\n{\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":7,\"total_tokens\":19}}",
        );
        assert!(extractor.present());
        assert_eq!(extractor.tokens(), (12, 7));
    }

    #[test]
    fn ignores_sse_metadata_across_writes() {
        const RECORD: &str = "data: {\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":7}}\n\n";
        const METADATA: &str = r#"{"usage":{"prompt_tokens":3,"completion_tokens":2}}"#;
        for field in [": ", "id: ", "event: "] {
            let frame = format!("{field}{METADATA}\r\ndata: [DONE]\r\n\r\n");
            let frame = frame.as_bytes();
            for split in 0..=frame.len() {
                let mut extractor = UsageExtractor::new_openai();
                extractor.consume(RECORD.as_bytes());
                for chunk in [&frame[..split], &frame[split..]] {
                    extractor.consume(chunk);
                    assert_eq!(extractor.tokens(), (12, 7), "field {field:?} split {split}");
                }
            }
        }
    }

    #[test]
    fn reads_pending_sse_data() {
        const TAIL: &str = "event: response.completed\ndata: {\"response\":{\"usage\":{\"input_tokens\":42,\ndata: \"output_tokens\":17}}}";
        let mut extractor = UsageExtractor::new_openai();
        for (i, byte) in TAIL.bytes().enumerate() {
            extractor.consume(&[byte]);
            let _ = i;
        }
        for suffix in ["", "\n", "\n"] {
            extractor.consume(suffix.as_bytes());
            assert_eq!(extractor.tokens(), (42, 17), "suffix {suffix:?}");
        }
    }

    #[test]
    fn json_after_keepalive_across_writes() {
        let body = format!(
            ": keepalive\n\n{}",
            r#"{"usage":{"prompt_tokens":12,"completion_tokens":7}}"#
        );
        let body = body.as_bytes();
        for split in 0..=body.len() {
            let mut extractor = UsageExtractor::new_openai();
            extractor.consume(&body[..split]);
            extractor.consume(&body[split..]);
            assert_eq!(extractor.tokens(), (12, 7), "split {split}");
        }
    }

    #[test]
    fn pending_sse_waits_for_complete_json() {
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(b"data: {\"usage\":{\"completion_tokens\":7}}\n\n");
        extractor.consume(b"data: {\"usage\":{\"completion_tokens\":1");
        assert_eq!(
            extractor.tokens(),
            (0, 7),
            "incomplete count must not replace previous usage"
        );
        extractor.consume(b"7}}");
        assert_eq!(
            extractor.tokens(),
            (0, 17),
            "complete payload before delimiter"
        );
    }

    #[test]
    fn pending_json_body_leftover_is_not_sse_peeked() {
        // Raw JSON leftover must not go through the SSE pending peek path
        // (starts_json_body early-return is independent of is_empty).
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(b"data: {\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":1}}\n\n");
        assert_eq!(extractor.tokens(), (5, 1));
        extractor.consume(br#"{"usage":{"prompt_tokens":99,"completion_tokens":99}"#);
        assert_eq!(
            extractor.tokens(),
            (5, 1),
            "incomplete JSON body leftover must not replace committed usage via peek"
        );
    }

    #[test]
    fn pending_sse_peek_does_not_commit_before_frame_delimiter() {
        let mut extractor = UsageExtractor::new_openai();
        extractor.consume(b"data: {\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\n\n");
        extractor.consume(b"data: {\"usage\":{\"prompt_tokens\":99,\"completion_tokens\":88}}");
        assert_eq!(extractor.tokens(), (99, 88));
        for _ in 0..2 {
            assert_eq!(extractor.tokens(), (99, 88));
        }
        extractor.consume(b"\n\n");
        assert_eq!(extractor.tokens(), (99, 88));
    }
}
