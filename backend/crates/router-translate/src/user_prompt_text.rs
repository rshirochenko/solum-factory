//! Extract user-prompt text from Anthropic message content with client-wrapper policy.
//!
//! Ports `user_prompt_text.go` from upstream `weave-os/router@dbea689221d4` (#3001).
//! Routing features use [`ClientWrapperPolicy::KeepTextAfterLeading`] so a real
//! instruction that shares a block with a leading client wrapper is kept.

use crate::anthropic::{AnthropicContentBlock, AnthropicMessage, AnthropicMessageContent};
use crate::client_injected::{is_claude_code_injected_block, without_leading_client_injected_text};

/// How to treat Claude Code / client-injected wrapper blocks when collecting
/// user prompt text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientWrapperPolicy {
    /// Drop any block that starts with a known client wrapper (legacy default).
    DropBlocks,
    /// Strip leading wrappers from string content and from wrapper blocks;
    /// keep whatever text remains (may still look like a wrapper prefix).
    StripLeading,
    /// Strip leading wrappers from array text blocks and keep trailing user
    /// text; drop blocks that are only a wrapper or whose leading wrapper
    /// never closes. String content is returned unchanged (upstream parity).
    KeepTextAfterLeading,
}

/// Collect user-prompt text from one Anthropic message `content` value.
pub fn user_prompt_text_with_policy(
    content: &AnthropicMessageContent,
    policy: ClientWrapperPolicy,
) -> String {
    match content {
        AnthropicMessageContent::Text(text) => {
            if policy == ClientWrapperPolicy::StripLeading {
                without_leading_client_injected_text(text)
            } else {
                text.clone()
            }
        }
        AnthropicMessageContent::Blocks(blocks) => {
            let mut out = String::new();
            for block in blocks {
                if matches!(block, AnthropicContentBlock::ToolResult { .. }) {
                    continue;
                }
                let AnthropicContentBlock::Text { text } = block else {
                    continue;
                };
                if text.is_empty() {
                    continue;
                }
                let mut text = text.clone();
                if is_claude_code_injected_block(&text) {
                    match policy {
                        ClientWrapperPolicy::DropBlocks => continue,
                        ClientWrapperPolicy::KeepTextAfterLeading => {
                            text = without_leading_client_injected_text(&text);
                            if text.is_empty() || is_claude_code_injected_block(&text) {
                                continue;
                            }
                        }
                        ClientWrapperPolicy::StripLeading => {
                            text = without_leading_client_injected_text(&text);
                            if text.is_empty() {
                                continue;
                            }
                        }
                    }
                }
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&text);
            }
            out
        }
    }
}

/// Concatenate user-turn prompt text for routing (`OnlyUserMessageText`).
///
/// Uses [`ClientWrapperPolicy::KeepTextAfterLeading`] so instructions that
/// trail a leading client wrapper remain visible to routing features.
pub fn anthropic_only_user_message_text(messages: &[AnthropicMessage]) -> String {
    let mut only_user = String::new();
    for msg in messages {
        if msg.role != "user" {
            continue;
        }
        let text =
            user_prompt_text_with_policy(&msg.content, ClientWrapperPolicy::KeepTextAfterLeading);
        if text.is_empty() {
            continue;
        }
        if !only_user.is_empty() {
            only_user.push('\n');
        }
        only_user.push_str(&text);
    }
    only_user
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anthropic::AnthropicMessagesRequest;

    /// Real newlines (post-JSON-parse form).
    const WRAPPER: &str = "</summary>\n<result>background task completed</result>\n<usage><total_tokens>0</total_tokens></usage>";
    /// JSON string escapes (`\n`) matching upstream raw-string + JSON decode.
    const WRAPPER_JSON: &str = r#"</summary>\n<result>background task completed</result>\n<usage><total_tokens>0</total_tokens></usage>"#;

    fn only_user_from_content_json(content: &str) -> String {
        let body = format!(
            r#"{{"model":"test","max_tokens":100,"messages":[{{"role":"user","content":{content}}}]}}"#
        );
        let req: AnthropicMessagesRequest =
            serde_json::from_str(&body).unwrap_or_else(|err| panic!("parse {body}: {err}"));
        anthropic_only_user_message_text(&req.messages)
    }

    #[test]
    fn keeps_instruction_after_leading_client_wrapper() {
        let cases = [
            (
                "plain instruction",
                r#"[{"type":"text","text":"please run the tests"}]"#,
                "please run the tests",
            ),
            (
                "wrapper then instruction in one block",
                &format!(r#"[{{"type":"text","text":"{WRAPPER_JSON}please run the tests"}}]"#),
                "please run the tests",
            ),
            (
                "wrapper and instruction in separate blocks",
                &format!(
                    r#"[{{"type":"text","text":"{WRAPPER_JSON}"}},{{"type":"text","text":"please run the tests"}}]"#
                ),
                "please run the tests",
            ),
            (
                "wrapper only",
                &format!(r#"[{{"type":"text","text":"{WRAPPER_JSON}"}}]"#),
                "",
            ),
            (
                "unterminated leading wrapper",
                r#"[{"type":"text","text":"</summary>\n<result>background task completed"}]"#,
                "",
            ),
            (
                "system reminder then instruction",
                r#"[{"type":"text","text":"<system-reminder>be careful</system-reminder>please run the tests"}]"#,
                "please run the tests",
            ),
        ];

        for (name, content, want) in cases {
            assert_eq!(
                only_user_from_content_json(content),
                want,
                "case={name} content={content}"
            );
        }
    }

    #[test]
    fn drop_policy_still_drops_whole_wrapper_block() {
        let content = AnthropicMessageContent::Blocks(vec![AnthropicContentBlock::Text {
            text: format!("{WRAPPER}please run the tests"),
        }]);
        assert_eq!(
            user_prompt_text_with_policy(&content, ClientWrapperPolicy::DropBlocks),
            ""
        );
        assert_eq!(
            user_prompt_text_with_policy(&content, ClientWrapperPolicy::KeepTextAfterLeading),
            "please run the tests"
        );
    }
}
