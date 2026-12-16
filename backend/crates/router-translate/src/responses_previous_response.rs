//! Keep `previous_response_id` turns on native OpenAI Responses.
//!
//! Mirrors upstream `internal/translate/responses_previous_response.go`
//! (`weave-os/router@3b61020826a8` / #3117): a non-empty string
//! `previous_response_id` means prior turns exist only upstream, so the serving
//! `/v1/responses` path must stay native OpenAI (no Chat Completions /
//! Anthropic translation). Route-decision callers that hold the conversation
//! themselves stay portable.

use serde_json::Value;

/// Transform report code when a prior response id forces native-only serving.
pub const RESPONSES_PREVIOUS_RESPONSE_NATIVE_ONLY: &str = "responses_previous_response_native_only";

/// True when `previous_response_id` is a non-empty JSON string.
///
/// Absent / `""` / `null` / non-string → false (portable).
#[must_use]
pub fn responses_body_has_previous_response_id(body: &Value) -> bool {
    body.get("previous_response_id")
        .and_then(Value::as_str)
        .is_some_and(|id| !id.is_empty())
}

/// Byte-slice convenience for [`responses_body_has_previous_response_id`].
#[must_use]
pub fn responses_bytes_have_previous_response_id(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .is_some_and(|v| responses_body_has_previous_response_id(&v))
}

/// True when an optional typed field carries a non-empty previous response id.
#[must_use]
pub fn previous_response_id_requires_native(previous_response_id: Option<&str>) -> bool {
    previous_response_id.is_some_and(|id| !id.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn non_empty_string_requires_native() {
        assert!(responses_body_has_previous_response_id(&json!({
            "model": "gpt-5",
            "previous_response_id": "resp_prior",
            "input": "now add tests"
        })));
        assert!(previous_response_id_requires_native(Some("resp_prior")));
    }

    #[test]
    fn absent_empty_null_non_string_stay_portable() {
        for body in [
            json!({"model":"gpt-5","input":"now add tests"}),
            json!({"model":"gpt-5","previous_response_id":"","input":"now add tests"}),
            json!({"model":"gpt-5","previous_response_id":null,"input":"now add tests"}),
            json!({"model":"gpt-5","previous_response_id":7,"input":"now add tests"}),
            json!({"model":"gpt-5","previous_response_id":{"id":"resp_prior"},"input":"now add tests"}),
        ] {
            assert!(
                !responses_body_has_previous_response_id(&body),
                "portable: {body}"
            );
        }
        assert!(!previous_response_id_requires_native(None));
        assert!(!previous_response_id_requires_native(Some("")));
    }
}
