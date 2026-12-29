//! OpenAI chat SSE in-band error detection for Anthropic stream translation (#3119).

use serde_json::{json, Value};

/// Default message when upstream reports a stream failure without detail.
pub const OPENAI_CHAT_STREAM_FAILURE_MESSAGE: &str = "upstream stream reported an error";

/// HTTP status + Anthropic-shaped error JSON for a failed OpenAI stream chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenAiStreamFailure {
    pub status: u16,
    pub anthropic_error_json: String,
}

/// Map HTTP status to Anthropic SSE `error.type`.
#[must_use]
pub fn anthropic_error_type_for_status(status: u16) -> &'static str {
    match status {
        429 => "rate_limit_error",
        503 => "overloaded_error",
        400..=499 => "invalid_request_error",
        _ => "api_error",
    }
}

/// True when an OpenAI chat.completion.chunk JSON body signals upstream failure.
#[must_use]
pub fn openai_chat_stream_failure(value: &Value) -> Option<OpenAiStreamFailure> {
    let upstream = value.get("error");
    let declared = upstream.is_some_and(|e| !e.is_null());
    let finish_error = value
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("error");
    if !declared && !finish_error {
        return None;
    }
    let status = openai_stream_error_status(upstream.unwrap_or(&Value::Null));
    let anthropic_error_json =
        openai_chat_stream_failure_body(upstream.unwrap_or(&Value::Null), status);
    Some(OpenAiStreamFailure {
        status,
        anthropic_error_json,
    })
}

#[must_use]
pub fn openai_stream_error_status(upstream: &Value) -> u16 {
    if let Some(code) = upstream.get("code") {
        if let Some(n) = code.as_u64() {
            if (400..=599).contains(&n) {
                return n as u16;
            }
        }
        if let Some(s) = code.as_str() {
            if let Ok(n) = s.parse::<u16>() {
                if (400..=599).contains(&n) {
                    return n;
                }
            }
            if let Some(status) = openai_stream_error_status_for_key(s) {
                return status;
            }
        }
    }
    if let Some(err_type) = upstream.get("type").and_then(Value::as_str) {
        if let Some(status) = openai_stream_error_status_for_key(err_type) {
            return status;
        }
    }
    502
}

fn openai_stream_error_status_for_key(key: &str) -> Option<u16> {
    match key {
        "context_length_exceeded" => Some(400),
        "rate_limit_exceeded" | "insufficient_quota" | "rate_limit_error" => Some(429),
        "invalid_request_error" => Some(400),
        "authentication_error" => Some(401),
        "permission_error" => Some(403),
        "not_found_error" => Some(404),
        _ => None,
    }
}

const UPSTREAM_ERROR_BODY_CAP: usize = 4096;

fn openai_chat_stream_failure_body(upstream: &Value, status: u16) -> String {
    let err_type = anthropic_error_type_for_status(status);
    if let Some(msg) = upstream.get("message").and_then(Value::as_str) {
        if !msg.is_empty() && upstream.to_string().len() <= UPSTREAM_ERROR_BODY_CAP {
            let mut body = json!({ "error": upstream });
            if let Some(err) = body.get_mut("error") {
                if let Some(obj) = err.as_object_mut() {
                    obj.insert("type".into(), json!(err_type));
                }
            }
            return body.to_string();
        }
    }
    let msg = upstream
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= UPSTREAM_ERROR_BODY_CAP)
        .unwrap_or(OPENAI_CHAT_STREAM_FAILURE_MESSAGE);
    json!({
        "type": "error",
        "error": {
            "type": err_type,
            "message": msg,
        }
    })
    .to_string()
}

/// Anthropic Messages SSE `event: error` body from a stream failure.
#[must_use]
pub fn anthropic_sse_error_data(failure: &OpenAiStreamFailure) -> String {
    failure.anthropic_error_json.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn anthropic_error_type_for_status_mapping() {
        assert_eq!(anthropic_error_type_for_status(429), "rate_limit_error");
        assert_eq!(anthropic_error_type_for_status(503), "overloaded_error");
        assert_eq!(
            anthropic_error_type_for_status(401),
            "invalid_request_error"
        );
        assert_eq!(
            anthropic_error_type_for_status(404),
            "invalid_request_error"
        );
        assert_eq!(
            anthropic_error_type_for_status(422),
            "invalid_request_error"
        );
        assert_eq!(anthropic_error_type_for_status(500), "api_error");
    }

    #[test]
    fn detects_error_object_and_finish_reason_error() {
        let err_obj = json!({"error":{"message":"upstream failed","code":"rate_limit_exceeded"}});
        assert!(openai_chat_stream_failure(&err_obj).is_some());
        let finish = json!({"choices":[{"finish_reason":"error"}]});
        assert!(openai_chat_stream_failure(&finish).is_some());
        let ok = json!({"error":null,"choices":[{"delta":{"content":"hi"},"finish_reason":null}]});
        assert!(openai_chat_stream_failure(&ok).is_none());
    }

    #[test]
    fn stream_error_status_matrix() {
        let cases = [
            (json!({"message":"upstream failed","code":429}), 429_u16),
            (json!({"message":"upstream failed","code":"500"}), 500),
            (json!({"message":"upstream failed","code":401}), 401),
            (
                json!({"message":"upstream failed","type":"authentication_error"}),
                401,
            ),
            (
                json!({"message":"upstream failed","type":"invalid_request_error","code":"context_length_exceeded"}),
                400,
            ),
            (
                json!({"message":"upstream failed","type":"server_error","code":"server_error"}),
                502,
            ),
            (json!({"message":"upstream failed","code":200}), 502),
        ];
        for (upstream, want_status) in cases {
            assert_eq!(
                openai_stream_error_status(&upstream),
                want_status,
                "upstream={upstream}"
            );
            let body = openai_chat_stream_failure_body(&upstream, want_status);
            let err_type = anthropic_error_type_for_status(want_status);
            assert!(
                body.contains(err_type),
                "body must include {err_type}: {body}"
            );
        }
    }
}
