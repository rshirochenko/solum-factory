//! Keep `router-translate` on the Worker graph for request shape checks.

use router_translate::{AnthropicMessagesRequest, OpenAiChatRequest};
use serde_json::Value;

/// Best-effort parse of an OpenAI Chat Completions body.
pub fn parse_openai_chat(body: &Value) -> Result<OpenAiChatRequest, String> {
    serde_json::from_value(body.clone()).map_err(|err| format!("invalid openai chat body: {err}"))
}

/// Best-effort parse of an Anthropic Messages body.
pub fn parse_anthropic_messages(body: &Value) -> Result<AnthropicMessagesRequest, String> {
    serde_json::from_value(body.clone())
        .map_err(|err| format!("invalid anthropic messages body: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_minimal_openai_chat() {
        let body = json!({
            "model": "gpt-4o-mini",
            "messages": [{"role": "user", "content": "hi"}]
        });
        let req = parse_openai_chat(&body).expect("parse");
        assert_eq!(req.messages.len(), 1);
    }

    #[test]
    fn parses_minimal_anthropic_messages() {
        let body = json!({
            "model": "claude-haiku-4-5",
            "max_tokens": 64,
            "messages": [{"role": "user", "content": "hi"}]
        });
        let req = parse_anthropic_messages(&body).expect("parse");
        assert_eq!(req.model.as_deref(), Some("claude-haiku-4-5"));
    }
}
