//! Integration coverage for keeping user text after a leading client wrapper.
//!
//! Mirrors upstream `TestUserPromptText_KeepsInstructionAfterLeadingClientWrapper`
//! (`weave-os/router@dbea689221d4` / #3001).

use router_translate::{anthropic_only_user_message_text, AnthropicMessagesRequest};

/// JSON escapes — decoded to real newlines by serde_json (upstream raw `\n` + JSON).
const WRAPPER_JSON: &str = r#"</summary>\n<result>background task completed</result>\n<usage><total_tokens>0</total_tokens></usage>"#;

fn only_user(content: &str) -> String {
    let body = format!(
        r#"{{"model":"test","max_tokens":100,"messages":[{{"role":"user","content":{content}}}]}}"#
    );
    let req: AnthropicMessagesRequest =
        serde_json::from_str(&body).unwrap_or_else(|err| panic!("parse {body}: {err}"));
    anthropic_only_user_message_text(&req.messages)
}

#[test]
fn plain_instruction() {
    assert_eq!(
        only_user(r#"[{"type":"text","text":"please run the tests"}]"#),
        "please run the tests"
    );
}

#[test]
fn wrapper_then_instruction_in_one_block() {
    let content = format!(r#"[{{"type":"text","text":"{WRAPPER_JSON}please run the tests"}}]"#);
    assert_eq!(only_user(&content), "please run the tests");
}

#[test]
fn wrapper_and_instruction_in_separate_blocks() {
    let content = format!(
        r#"[{{"type":"text","text":"{WRAPPER_JSON}"}},{{"type":"text","text":"please run the tests"}}]"#
    );
    assert_eq!(only_user(&content), "please run the tests");
}

#[test]
fn wrapper_only_dropped() {
    let content = format!(r#"[{{"type":"text","text":"{WRAPPER_JSON}"}}]"#);
    assert_eq!(only_user(&content), "");
}

#[test]
fn unterminated_leading_wrapper_dropped() {
    assert_eq!(
        only_user(r#"[{"type":"text","text":"</summary>\n<result>background task completed"}]"#),
        ""
    );
}

#[test]
fn system_reminder_then_instruction() {
    assert_eq!(
        only_user(
            r#"[{"type":"text","text":"<system-reminder>be careful</system-reminder>please run the tests"}]"#
        ),
        "please run the tests"
    );
}
