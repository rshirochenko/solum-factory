//! Request / conversation identity helpers (upstream `internal/requestcontext`).
//!
//! Mirrors `MetadataSessionID` from weave-os/router `@ce358a2fe59d`: legacy raw
//! session ids are bounded to 64 **bytes**, clipped back to a UTF-8 character
//! boundary so multi-byte runes are never split.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

/// Max bytes retained for unstructured metadata / chat `user` fallbacks.
pub const LEGACY_RAW_SESSION_ID_LIMIT: usize = 64;

/// Conversation surface that selects which body fields project a session id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversationSurface {
    /// Anthropic Messages (`/v1/messages`).
    Anthropic,
    /// OpenAI Chat Completions (`/v1/chat/completions`).
    Chat,
    /// OpenAI Responses (`/v1/responses`).
    Responses,
    /// Google Gemini generateContent.
    Gemini,
}

static CLIENT_SESSION_EMBEDDED_UUID: LazyLock<Regex> = LazyLock::new(client_session_embedded_uuid);
static CLIENT_SESSION_TRAILING_UUID: LazyLock<Regex> = LazyLock::new(client_session_trailing_uuid);

fn client_session_embedded_uuid() -> Regex {
    // Compile failure is a programmer error in the static pattern.
    #[allow(clippy::unwrap_used)]
    {
        Regex::new(
            r"(?i)session[_\-]?(?:id[=:])?([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})",
        )
        .unwrap()
    }
}

fn client_session_trailing_uuid() -> Regex {
    #[allow(clippy::unwrap_used)]
    {
        Regex::new(
            r"([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})$",
        )
        .unwrap()
    }
}

/// Clip `raw` to at most [`LEGACY_RAW_SESSION_ID_LIMIT`] bytes on a char boundary.
///
/// Upstream Go used `utf8.RuneStart`; Rust's `str::is_char_boundary` is the
/// equivalent check (UTF-8 lead / ASCII byte).
#[must_use]
pub fn clip_legacy_raw_session_id(raw: &str) -> &str {
    if raw.len() <= LEGACY_RAW_SESSION_ID_LIMIT {
        return raw;
    }
    let mut limit = LEGACY_RAW_SESSION_ID_LIMIT;
    while limit > 0 && !raw.is_char_boundary(limit) {
        limit -= 1;
    }
    &raw[..limit]
}

/// Resolve a session id from an unstructured metadata / chat-user string.
///
/// Order matches upstream `MetadataSessionID`:
/// 1. JSON object keys `session_id` / `sessionId` / `conversation_id` / `conversationId`
/// 2. Embedded `session[_-]?(id[=:])?<uuid>` substring
/// 3. Trailing UUID
/// 4. Legacy raw string, UTF-8-safe clipped to 64 bytes
#[must_use]
pub fn metadata_session_id(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }

    if raw.as_bytes().first() == Some(&b'{') {
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) {
            for key in [
                "session_id",
                "sessionId",
                "conversation_id",
                "conversationId",
            ] {
                if let Some(Value::String(id)) = map.get(key) {
                    if !id.is_empty() {
                        return id.clone();
                    }
                }
            }
        }
    }

    if let Some(caps) = CLIENT_SESSION_EMBEDDED_UUID.captures(raw) {
        if let Some(m) = caps.get(1) {
            return m.as_str().to_string();
        }
    }

    if let Some(caps) = CLIENT_SESSION_TRAILING_UUID.captures(raw) {
        if let Some(m) = caps.get(1) {
            return m.as_str().to_string();
        }
    }

    clip_legacy_raw_session_id(raw).to_string()
}

/// Body-projected session id for a conversation surface (upstream `BodySessionID`).
///
/// Chat prefers the top-level `user` field; other surfaces use `metadata.user_id`.
#[must_use]
pub fn body_session_id(body: &Value, surface: ConversationSurface) -> String {
    if surface == ConversationSurface::Chat {
        if let Some(raw) = body.get("user").and_then(Value::as_str) {
            if !raw.is_empty() {
                return metadata_session_id(raw);
            }
        }
    }
    body.pointer("/metadata/user_id")
        .and_then(Value::as_str)
        .map(metadata_session_id)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_raw_is_empty() {
        assert_eq!(metadata_session_id(""), "");
    }

    #[test]
    fn json_session_id_key() {
        assert_eq!(
            metadata_session_id(r#"{"session_id":"from-json"}"#),
            "from-json"
        );
        assert_eq!(metadata_session_id(r#"{"conversationId":"conv"}"#), "conv");
    }

    #[test]
    fn embedded_uuid() {
        const SESSION_UUID: &str = "12345678-1234-1234-1234-123456789abc";
        let raw = format!("user_account_session_{SESSION_UUID}");
        assert_eq!(metadata_session_id(&raw), SESSION_UUID);
    }

    #[test]
    fn trailing_uuid() {
        const SESSION_UUID: &str = "12345678-1234-1234-1234-123456789abc";
        let raw = format!("prefix_{SESSION_UUID}");
        assert_eq!(metadata_session_id(&raw), SESSION_UUID);
    }

    #[test]
    fn legacy_raw_bound_ascii() {
        let raw = "a".repeat(65);
        assert_eq!(metadata_session_id(&raw), "a".repeat(64));
        assert_eq!(clip_legacy_raw_session_id(&raw).len(), 64);
    }

    #[test]
    fn legacy_raw_bound_keeps_whole_characters() {
        // Upstream golden: "a" + 40×"é" → "a" + 31×"é" (63 bytes, char-aligned).
        let raw = format!("a{}", "é".repeat(40));
        let want = format!("a{}", "é".repeat(31));
        assert_eq!(raw.len(), 81);
        assert_eq!(want.len(), 63);
        assert_eq!(metadata_session_id(&raw), want);
        assert!(
            metadata_session_id(&raw).is_char_boundary(metadata_session_id(&raw).len()),
            "result must be valid UTF-8 / char-aligned"
        );
    }

    #[test]
    fn clip_does_not_split_multibyte_at_exact_limit() {
        // 32 × "é" = 64 bytes exactly — keep all.
        let raw = "é".repeat(32);
        assert_eq!(raw.len(), 64);
        assert_eq!(clip_legacy_raw_session_id(&raw), raw);
        // One more rune pushes past the limit; drop the partial trailing rune.
        let over = format!("{raw}é");
        assert_eq!(over.len(), 66);
        assert_eq!(clip_legacy_raw_session_id(&over), raw);
    }

    #[test]
    fn chat_body_user_before_metadata() {
        let body = json!({
            "user": "body",
            "metadata": { "user_id": "other" }
        });
        assert_eq!(body_session_id(&body, ConversationSurface::Chat), "body");
    }

    #[test]
    fn chat_legacy_raw_bound_keeps_whole_characters() {
        let user = format!("a{}", "é".repeat(40));
        let want = format!("a{}", "é".repeat(31));
        let body = json!({ "user": user });
        assert_eq!(body_session_id(&body, ConversationSurface::Chat), want);
    }

    #[test]
    fn responses_uses_metadata_not_user() {
        let body = json!({
            "user": "ignored",
            "metadata": { "user_id": "body" }
        });
        assert_eq!(
            body_session_id(&body, ConversationSurface::Responses),
            "body"
        );
    }
}
