//! Incremental usage extraction from provider response bodies / SSE streams.
//!
//! Mirrors the Solum subset of upstream `internal/telemetry.UsageExtractor`
//! needed for OpenAI-compatible accounting across non-stream JSON, single-line
//! SSE, and multiline SSE (`data:` joins) — Cloudflare/PostHog only (no OTEL).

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
        (self.input_tokens, self.output_tokens)
    }

    /// `(cache_write, cache_read)` tokens. Write is always 0 for OpenAI
    /// `cached_tokens` (read-only); matches upstream `CacheTokens`.
    #[must_use]
    pub fn cache_tokens(&self) -> (u64, u64) {
        (0, self.cached_tokens)
    }

    /// Whether any usage object has been observed.
    #[must_use]
    pub fn present(&self) -> bool {
        self.present
    }

    fn scan_buffer(&mut self) {
        let buf = std::mem::take(&mut self.leftover);
        // Upstream #3313: a native JSON body (no SSE framing) must account
        // before settlement — prefer JSON extraction when the leftover opens
        // with `{` / `[` after ASCII whitespace.
        if starts_json_body(&buf) {
            self.leftover = buf;
            self.try_extract_from_json();
            return;
        }
        // Advance by re-slicing (not `offset += consumed`) so `+=`→`*=` cannot
        // hang the scanner when cargo-mutants rewrites arithmetic.
        let mut rest = buf.as_slice();
        while let Some((event, consumed)) = split_next_event(rest) {
            debug_assert!(consumed > 0, "split_next_event must make progress");
            // Join multiline / bare `data` fields then TrimSpace (upstream
            // ParseJSONEvent / #3296) so usage JSON spanning data: lines accounts.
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
        self.try_extract_from_json();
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
        assert!(!extractor.present(), "incomplete frame must wait");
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
}
