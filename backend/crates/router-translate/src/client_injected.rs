//! Claude Code / client-injected wrapper detection and stripping.
//!
//! Ports helpers from upstream `internal/translate/features.go` and
//! `WithoutLeadingClientInjectedText` from `escalation_decorations.go`
//! (`weave-os/router@dbea689221d4` / #3001).

/// Prefixes that mark a text block as Claude Code / client injected.
const CLAUDE_CODE_INJECTED_BLOCK_PREFIXES: &[&str] = &[
    "<system-reminder>",
    "<command-name>",
    "<command-message>",
    "<command-args>",
    "<local-command-stdout>",
    "<local-command-stderr>",
    "<local-command-caveat>",
    "<task-notification>",
    "</summary>\n<result>",
];

/// True when `text` (after leading whitespace) starts with a known client wrapper.
pub fn is_claude_code_injected_block(text: &str) -> bool {
    let trimmed = trim_left_ws(text);
    CLAUDE_CODE_INJECTED_BLOCK_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}

/// Strip every leading closed client-injected wrapper, keeping trailing user text.
///
/// If a leading wrapper never closes, the original `text` is returned unchanged
/// (callers that drop wrapper-only blocks treat that as empty via
/// [`is_claude_code_injected_block`]).
pub fn without_leading_client_injected_text(text: &str) -> String {
    let mut remainder = text.to_owned();
    let mut stripped = false;
    loop {
        let trimmed = trim_left_ws(&remainder);
        if !is_claude_code_injected_block(trimmed) {
            return if stripped {
                remainder.trim().to_owned()
            } else {
                remainder
            };
        }
        let block_end = leading_claude_code_injected_block_end(trimmed);
        if block_end == 0 {
            return remainder;
        }
        remainder = trimmed[block_end..].to_owned();
        stripped = true;
    }
}

/// Byte length of the leading injected block in `trimmed`, or `0` if incomplete.
fn leading_claude_code_injected_block_end(trimmed: &str) -> usize {
    if trimmed.starts_with("</summary>\n<result>") {
        let Some(result_end) = trimmed.find("</result>") else {
            return 0;
        };
        let mut block_end = result_end + "</result>".len();
        let after_result = &trimmed[block_end..];
        let remainder = trim_left_ws(after_result);
        if remainder.starts_with("<usage>") {
            let Some(usage_end) = remainder.find("</usage>") else {
                return 0;
            };
            // Map remainder-relative end back into `trimmed`.
            let remainder_offset = trimmed.len() - remainder.len();
            block_end = remainder_offset + usage_end + "</usage>".len();
        }
        return block_end;
    }
    if !is_claude_code_injected_block(trimmed) {
        return 0;
    }
    let Some(opening_tag_end) = trimmed.find('>') else {
        return 0;
    };
    // Tag name is between '<' and first '>': `<system-reminder>` → `system-reminder`.
    let tag_name = &trimmed[1..opening_tag_end];
    let closing_tag = format!("</{tag_name}>");
    let after_open = &trimmed[opening_tag_end + 1..];
    let Some(closing_rel) = after_open.find(&closing_tag) else {
        return 0;
    };
    opening_tag_end + 1 + closing_rel + closing_tag.len()
}

fn trim_left_ws(s: &str) -> &str {
    s.trim_start_matches([' ', '\t', '\r', '\n'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_system_reminder_and_keeps_instruction() {
        let text = "<system-reminder>be careful</system-reminder>please run the tests";
        assert_eq!(
            without_leading_client_injected_text(text),
            "please run the tests"
        );
    }

    #[test]
    fn unterminated_summary_wrapper_left_unchanged() {
        let text = "</summary>\n<result>background task completed";
        assert_eq!(without_leading_client_injected_text(text), text);
        assert!(is_claude_code_injected_block(text));
    }

    #[test]
    fn quoted_result_wrapper_with_usage_strips_cleanly() {
        let wrapper = "</summary>\n<result>background task completed</result>\n<usage><total_tokens>0</total_tokens></usage>";
        assert_eq!(
            without_leading_client_injected_text(&format!("{wrapper}please run the tests")),
            "please run the tests"
        );
        assert_eq!(without_leading_client_injected_text(wrapper), "");
    }
}
