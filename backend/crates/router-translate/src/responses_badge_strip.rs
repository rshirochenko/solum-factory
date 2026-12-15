//! Single-pass byte splicing for Responses `input` cleanup.
//!
//! Ports upstream `internal/translate/responses_badge_strip.go`
//! (`78f35082a801` — perf: single-pass byte splicing for Responses input cleanup).

use crate::json_span::{top_level_field, JsonSpan, SpanKind};
use crate::message_strip::{append_message_json_string_no_html_escape, strip_feedback_footer_text};
use crate::notice::{
    FIRST_ROUTED_PROMPT_CONFIRMATION, FIRST_ROUTED_PROMPT_END_CONFIRMATION, RESCUE_DETAIL_PREFIX,
    ROUTER_NOTICE_SENTINEL, SLOW_START_PREFIX,
};

const FEEDBACK_FOOTER_MARKER: &str = "_Weave Router feedback:_ ";
const JSON_UNICODE_ESCAPE: &[u8] = br"\u";

/// Strip leading router routing badges from assistant messages in Responses `input`.
///
/// Unchanged bodies keep original bytes. When items change, the `input` array is
/// rebuilt by splicing original item bytes and re-encoding only replaced strings
/// without HTML escaping.
pub fn strip_routing_badge_from_responses_input(
    body: &[u8],
) -> Result<Vec<u8>, TranslateStripError> {
    let Some(input) = top_level_field(body, "input").filter(|s| s.is_array()) else {
        return Ok(body.to_vec());
    };

    let mut rw = ResponsesInputRewriter::new(body, input);
    input.each_array_elem(|item| {
        if let Err(err) = process_badge_item(item, &mut rw) {
            rw.error = Some(err);
            return false;
        }
        true
    });
    if let Some(err) = rw.error.take() {
        return Err(err);
    }
    Ok(rw.finish())
}

/// Strip Weave feedback footers (and first-routed prompt markers) from assistant
/// message text in Responses `input`.
pub fn strip_feedback_footer_from_responses_input(
    body: &[u8],
) -> Result<Vec<u8>, TranslateStripError> {
    if !contains_slice(body, FEEDBACK_FOOTER_MARKER.as_bytes())
        && !contains_slice(body, ROUTER_NOTICE_SENTINEL.as_bytes())
        && !contains_slice(body, JSON_UNICODE_ESCAPE)
    {
        return Ok(body.to_vec());
    }

    let Some(input) = top_level_field(body, "input").filter(|s| s.is_array()) else {
        return Ok(body.to_vec());
    };

    let mut rw = ResponsesInputRewriter::new(body, input);
    input.each_array_elem(|item| {
        if let Err(err) = process_footer_item(item, &mut rw) {
            rw.error = Some(err);
            return false;
        }
        true
    });
    if let Some(err) = rw.error.take() {
        return Err(err);
    }
    Ok(rw.finish())
}

/// Errors from Responses input strip helpers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TranslateStripError {
    #[error("invalid responses JSON: {0}")]
    InvalidJson(&'static str),
}

fn contains_slice(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

struct ResponsesInputRewriter<'a> {
    body: &'a [u8],
    input_start: usize,
    input_end: usize,
    first_item_start: usize,
    last_unchanged_end: usize,
    unchanged_count: usize,
    kept_items: usize,
    changed: bool,
    buf: Vec<u8>,
    error: Option<TranslateStripError>,
}

impl<'a> ResponsesInputRewriter<'a> {
    fn new(body: &'a [u8], input: JsonSpan<'a>) -> Self {
        Self {
            body,
            input_start: input.index,
            input_end: input.index + input.raw.len(),
            first_item_start: 0,
            last_unchanged_end: 0,
            unchanged_count: 0,
            kept_items: 0,
            changed: false,
            buf: Vec::new(),
            error: None,
        }
    }

    fn ensure_buf(&mut self) {
        if self.changed {
            return;
        }
        self.changed = true;
        self.buf = Vec::with_capacity(self.body.len());
        self.buf.extend_from_slice(&self.body[..self.input_start]);
        self.buf.push(b'[');
        if self.unchanged_count > 0 {
            self.buf
                .extend_from_slice(&self.body[self.first_item_start..self.last_unchanged_end]);
            self.kept_items = self.unchanged_count;
        }
    }

    fn keep_item(&mut self, item: JsonSpan<'a>) {
        if !self.changed {
            if self.unchanged_count == 0 {
                self.first_item_start = item.index;
            }
            self.last_unchanged_end = item.index + item.raw.len();
            self.unchanged_count += 1;
            return;
        }
        if self.kept_items > 0 {
            self.buf.push(b',');
        }
        self.buf
            .extend_from_slice(&self.body[item.index..item.index + item.raw.len()]);
        self.kept_items += 1;
    }

    fn drop_item(&mut self) {
        self.ensure_buf();
    }

    fn begin_modified_item(&mut self, item: JsonSpan<'a>) -> usize {
        self.ensure_buf();
        if self.kept_items > 0 {
            self.buf.push(b',');
        }
        item.index
    }

    fn splice_string(&mut self, cursor: usize, target: JsonSpan<'a>, value: &str) -> usize {
        self.buf.extend_from_slice(&self.body[cursor..target.index]);
        append_message_json_string_no_html_escape(&mut self.buf, value.as_bytes());
        target.index + target.raw.len()
    }

    fn finish_modified_item(&mut self, item: JsonSpan<'a>, cursor: usize) {
        self.buf
            .extend_from_slice(&self.body[cursor..item.index + item.raw.len()]);
        self.kept_items += 1;
    }

    fn replace_item_span(&mut self, item: JsonSpan<'a>, target: JsonSpan<'a>, value: &str) {
        let cursor = self.begin_modified_item(item);
        let cursor = self.splice_string(cursor, target, value);
        self.finish_modified_item(item, cursor);
    }

    fn finish(mut self) -> Vec<u8> {
        if !self.changed {
            return self.body.to_vec();
        }
        self.buf.push(b']');
        self.buf.extend_from_slice(&self.body[self.input_end..]);
        self.buf
    }
}

fn process_badge_item<'a>(
    item: JsonSpan<'a>,
    rw: &mut ResponsesInputRewriter<'a>,
) -> Result<(), TranslateStripError> {
    let Some(content) = parse_responses_assistant_message(item) else {
        rw.keep_item(item);
        return Ok(());
    };

    match content.kind() {
        SpanKind::String => {
            let Some(decoded) = content.string_value() else {
                rw.keep_item(item);
                return Ok(());
            };
            let stripped = strip_responses_terminal_badges(&decoded);
            if stripped == decoded {
                rw.keep_item(item);
                return Ok(());
            }
            if stripped.is_empty() {
                rw.drop_item();
                return Ok(());
            }
            rw.replace_item_span(item, content, &stripped);
            Ok(())
        }
        SpanKind::Array => {
            let (matched, stripped, item_changed, drop_item) =
                strip_badge_from_assistant_array(content);
            if drop_item {
                rw.drop_item();
                return Ok(());
            }
            if !item_changed {
                rw.keep_item(item);
                return Ok(());
            }
            let Some(matched) = matched else {
                rw.keep_item(item);
                return Ok(());
            };
            rw.replace_item_span(item, matched, &stripped);
            Ok(())
        }
        _ => {
            rw.keep_item(item);
            Ok(())
        }
    }
}

fn process_footer_item<'a>(
    item: JsonSpan<'a>,
    rw: &mut ResponsesInputRewriter<'a>,
) -> Result<(), TranslateStripError> {
    let Some(content) = parse_responses_assistant_message(item) else {
        rw.keep_item(item);
        return Ok(());
    };

    match content.kind() {
        SpanKind::String => {
            let Some(decoded) = content.string_value() else {
                rw.keep_item(item);
                return Ok(());
            };
            let stripped = strip_replayed_footer_text(&decoded);
            if stripped == decoded {
                rw.keep_item(item);
                return Ok(());
            }
            rw.replace_item_span(item, content, &stripped);
            Ok(())
        }
        SpanKind::Array => {
            let mut item_modified = false;
            let mut item_cursor = 0usize;
            content.each_array_elem(|part| {
                let (part_type, text_val) = parse_responses_content_part(part);
                if !is_responses_text_part_type(&part_type) {
                    return true;
                }
                let Some(text_val) = text_val else {
                    return true;
                };
                let Some(decoded) = text_val.string_value() else {
                    return true;
                };
                let stripped = strip_replayed_footer_text(&decoded);
                if stripped == decoded {
                    return true;
                }
                if !item_modified {
                    item_cursor = rw.begin_modified_item(item);
                    item_modified = true;
                }
                item_cursor = rw.splice_string(item_cursor, text_val, &stripped);
                true
            });
            if item_modified {
                rw.finish_modified_item(item, item_cursor);
            } else {
                rw.keep_item(item);
            }
            Ok(())
        }
        _ => {
            rw.keep_item(item);
            Ok(())
        }
    }
}

fn parse_responses_assistant_message<'a>(item: JsonSpan<'a>) -> Option<JsonSpan<'a>> {
    if item.kind() != SpanKind::Object {
        return None;
    }
    let item_type = item
        .first_object_field("type")
        .and_then(|v| v.string_value())
        .unwrap_or_default();
    if !item_type.is_empty() && item_type != "message" {
        return None;
    }
    let role = item
        .first_object_field("role")
        .and_then(|v| v.string_value())
        .unwrap_or_default();
    if role != "assistant" {
        return None;
    }
    item.first_object_field("content")
}

fn parse_responses_content_part<'a>(part: JsonSpan<'a>) -> (String, Option<JsonSpan<'a>>) {
    if part.kind() != SpanKind::Object {
        return (String::new(), None);
    }
    let part_type = part
        .first_object_field("type")
        .and_then(|v| v.string_value())
        .unwrap_or_default();
    let text_val = part.first_object_field("text");
    (part_type, text_val)
}

fn is_responses_text_part_type(part_type: &str) -> bool {
    matches!(part_type, "input_text" | "output_text" | "text")
}

fn strip_badge_from_assistant_array<'a>(
    content: JsonSpan<'a>,
) -> (Option<JsonSpan<'a>>, String, bool, bool) {
    let mut matched: Option<JsonSpan<'a>> = None;
    let mut stripped = String::new();
    let mut item_changed = false;
    let mut drop_item = false;
    let mut part_index = 0usize;

    content.each_array_elem(|part| {
        let (part_type, text_val) = parse_responses_content_part(part);
        if !is_responses_text_part_type(&part_type) {
            part_index += 1;
            return true;
        }
        let text = text_val
            .as_ref()
            .and_then(|t| t.string_value())
            .unwrap_or_default();
        stripped = strip_responses_terminal_badges(&text);
        if stripped != text {
            matched = text_val;
            item_changed = true;
        }
        if stripped.is_empty() && !responses_content_has_body(content, part_index) {
            drop_item = true;
        }
        false
    });

    (matched, stripped, item_changed, drop_item)
}

fn responses_content_has_body(content: JsonSpan<'_>, skip_index: usize) -> bool {
    let mut has_body = false;
    let mut index = 0usize;
    content.each_array_elem(|part| {
        if index == skip_index {
            index += 1;
            return true;
        }
        index += 1;
        let (part_type, text_val) = parse_responses_content_part(part);
        let text = text_val
            .as_ref()
            .and_then(|t| t.string_value())
            .unwrap_or_default();
        if !is_responses_text_part_type(&part_type) || !text.is_empty() {
            has_body = true;
            return false;
        }
        true
    });
    has_body
}

/// Strip feedback footers and first-routed prompt markers from replayed text.
fn strip_replayed_footer_text(text: &str) -> String {
    let (text, _) = strip_feedback_footer_text(text);
    if text.contains(ROUTER_NOTICE_SENTINEL) {
        strip_first_routed_prompt(&text)
    } else {
        text
    }
}

fn strip_first_routed_prompt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let Some(sentinel_at) = rest.find(ROUTER_NOTICE_SENTINEL) else {
            out.push_str(rest);
            return out;
        };
        let mut start = sentinel_at;
        while start > 0 && rest.as_bytes()[start - 1] == b'\n' {
            start -= 1;
        }
        let after_sentinel = sentinel_at + ROUTER_NOTICE_SENTINEL.len();
        let after = &rest[after_sentinel..];
        let matched = if after.starts_with(FIRST_ROUTED_PROMPT_CONFIRMATION) {
            Some(FIRST_ROUTED_PROMPT_CONFIRMATION.len())
        } else if after.starts_with(FIRST_ROUTED_PROMPT_END_CONFIRMATION) {
            Some(FIRST_ROUTED_PROMPT_END_CONFIRMATION.len())
        } else {
            None
        };
        let Some(msg_len) = matched else {
            out.push_str(&rest[..after_sentinel]);
            rest = &rest[after_sentinel..];
            continue;
        };
        let mut end = after_sentinel + msg_len;
        while end < rest.len() && rest.as_bytes()[end] == b'\n' {
            end += 1;
        }
        out.push_str(&rest[..start]);
        rest = &rest[end..];
    }
}

/// Ports upstream `stripResponsesTerminalBadges` after the single-pass rewrite.
pub(crate) fn strip_responses_terminal_badges(text: &str) -> String {
    let mut text = text.to_string();
    while text.starts_with(ROUTER_NOTICE_SENTINEL) {
        let rest = &text[ROUTER_NOTICE_SENTINEL.len()..];
        let Some(sep) = rest.find("\n\n") else {
            return text;
        };
        let after = &rest[sep + 2..];
        if !after.starts_with(SLOW_START_PREFIX) {
            text = after.to_string();
            continue;
        }
        if let Some(end) = match_terminal_badge_prefix(&text) {
            text = text[end..].to_string();
            continue;
        }
        return text;
    }
    text
}

fn match_terminal_badge_prefix(text: &str) -> Option<usize> {
    let first_prefix = format!("{ROUTER_NOTICE_SENTINEL}{FIRST_ROUTED_PROMPT_CONFIRMATION}\n\n");
    if text.starts_with(&first_prefix) {
        return Some(first_prefix.len());
    }
    if !text.starts_with(ROUTER_NOTICE_SENTINEL) {
        return None;
    }
    let after_sentinel = &text[ROUTER_NOTICE_SENTINEL.len()..];
    let sep = after_sentinel.find("\n\n")?;
    let mut end = ROUTER_NOTICE_SENTINEL.len() + sep + 2;
    if text[end..].starts_with(RESCUE_DETAIL_PREFIX) {
        let after_prefix = end + RESCUE_DETAIL_PREFIX.len();
        if let Some(nl) = text[after_prefix..].find('\n') {
            let first_nl = after_prefix + nl;
            if text[first_nl..].starts_with("\n\n") {
                end = first_nl + 2;
            }
        }
    }
    Some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_feedback_footer_via_replayed_helper() {
        let input = "answer\n\n_Weave Router feedback:_ good";
        assert_eq!(strip_replayed_footer_text(input), "answer");
    }

    #[test]
    fn strip_terminal_badges_stacked() {
        let stacked = format!(
            "{ROUTER_NOTICE_SENTINEL}**Weave Router** — m1\n\n{ROUTER_NOTICE_SENTINEL}**Weave Router** — m2\n\nstacked"
        );
        assert_eq!(strip_responses_terminal_badges(&stacked), "stacked");
    }
}
