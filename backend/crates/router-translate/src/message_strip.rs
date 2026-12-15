//! Single-pass byte splicing for OpenAI/Anthropic `messages` and Gemini
//! `contents` cleanup (routing markers + feedback footers).
//!
//! Mirrors upstream `internal/translate/message_strip.go` (`c2df470627c6` /
//! weave-os/router#3145).

use crate::json_span::{top_level_field, JsonSpan, SpanKind};
use crate::notice::{
    LEGACY_ROUTING_MARKER_PREFIX, ROUTER_NOTICE_SENTINEL, ROUTING_MARKER_PATTERN, SLOW_START_PREFIX,
};

const MESSAGE_FEEDBACK_FOOTER_MARKER: &str = "_Weave Router feedback:_ ";
const MESSAGE_JSON_HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const MESSAGE_JSON_UNICODE_ESCAPE: &[u8] = br"\u";

type TextStripFn = fn(&str) -> (String, bool);

/// Strip Weave routing markers from OpenAI/Anthropic `messages` text.
pub fn strip_routing_marker_from_messages(body: &[u8]) -> Vec<u8> {
    if !body_may_contain_routing_marker(body) {
        return body.to_vec();
    }
    strip_from_messages(body, strip_routing_marker_text)
}

/// Strip Weave feedback footers from OpenAI/Anthropic `messages` text.
pub fn strip_feedback_footer_from_messages(body: &[u8]) -> Vec<u8> {
    if !body_may_contain_feedback_footer(body) {
        return body.to_vec();
    }
    strip_from_messages(body, strip_feedback_footer_text)
}

/// Strip Weave feedback footers from Gemini `contents` parts.
pub fn strip_feedback_footer_from_gemini_contents(body: &[u8]) -> Vec<u8> {
    if !body_may_contain_feedback_footer(body) {
        return body.to_vec();
    }
    strip_from_gemini_contents(body, strip_feedback_footer_text)
}

/// Strip Weave routing markers from Gemini `contents` parts.
pub fn strip_routing_marker_from_gemini_contents(body: &[u8]) -> Vec<u8> {
    if !body_may_contain_routing_marker(body) {
        return body.to_vec();
    }
    strip_from_gemini_contents(body, strip_routing_marker_text)
}

fn body_may_contain_routing_marker(body: &[u8]) -> bool {
    body.windows(ROUTER_NOTICE_SENTINEL.len())
        .any(|w| w == ROUTER_NOTICE_SENTINEL.as_bytes())
        || body
            .windows(LEGACY_ROUTING_MARKER_PREFIX.len())
            .any(|w| w == LEGACY_ROUTING_MARKER_PREFIX.as_bytes())
        || body
            .windows(MESSAGE_JSON_UNICODE_ESCAPE.len())
            .any(|w| w == MESSAGE_JSON_UNICODE_ESCAPE)
}

fn body_may_contain_feedback_footer(body: &[u8]) -> bool {
    body.windows(MESSAGE_FEEDBACK_FOOTER_MARKER.len())
        .any(|w| w == MESSAGE_FEEDBACK_FOOTER_MARKER.as_bytes())
        || body
            .windows(MESSAGE_JSON_UNICODE_ESCAPE.len())
            .any(|w| w == MESSAGE_JSON_UNICODE_ESCAPE)
}

pub(crate) fn strip_routing_marker_text(text: &str) -> (String, bool) {
    let has_sentinel = text.contains(ROUTER_NOTICE_SENTINEL);
    let has_legacy = text.contains(LEGACY_ROUTING_MARKER_PREFIX);
    if !has_sentinel && !has_legacy {
        return (text.to_string(), false);
    }
    if let Some(after) = fast_strip_leading_routing_marker(text, ROUTER_NOTICE_SENTINEL) {
        return (after, true);
    }
    if let Some(after) = fast_strip_leading_routing_marker(text, LEGACY_ROUTING_MARKER_PREFIX) {
        return (after, true);
    }
    let stripped = ROUTING_MARKER_PATTERN.replace_all(text, "").into_owned();
    let changed = stripped != text;
    (stripped, changed)
}

fn fast_strip_leading_routing_marker(text: &str, prefix: &str) -> Option<String> {
    let rest = text.strip_prefix(prefix)?;
    let sep = rest.find("\n\n")?;
    let after = &rest[sep + 2..];
    if after.starts_with(SLOW_START_PREFIX) {
        return None;
    }
    if after.contains(ROUTER_NOTICE_SENTINEL) || after.contains(LEGACY_ROUTING_MARKER_PREFIX) {
        return None;
    }
    // Note: RescueDetailPrefix ("↳ switched: ") starts with SlowStartPrefix ("↳ "),
    // so rescue-detail cases fall through to the regex path — matching upstream.
    Some(after.to_string())
}

pub(crate) fn strip_feedback_footer_text(text: &str) -> (String, bool) {
    let Some(mut idx) = text.find(MESSAGE_FEEDBACK_FOOTER_MARKER) else {
        return (text.to_string(), false);
    };
    let mut out = String::new();
    let mut pos = 0;
    loop {
        let mut start = idx;
        while start > pos && text.as_bytes()[start - 1] == b'\n' {
            start -= 1;
        }
        let after = idx + MESSAGE_FEEDBACK_FOOTER_MARKER.len();
        let end = text[after..]
            .find('\n')
            .map(|nl| after + nl)
            .unwrap_or(text.len());
        if pos == 0 && end == text.len() {
            return (text[..start].to_string(), true);
        }
        if out.capacity() == 0 {
            out.reserve(text.len().saturating_sub(end - start));
        }
        out.push_str(&text[pos..start]);
        pos = end;
        match text[pos..].find(MESSAGE_FEEDBACK_FOOTER_MARKER) {
            Some(next) => idx = pos + next,
            None => {
                out.push_str(&text[pos..]);
                return (out, true);
            }
        }
    }
}

fn strip_from_messages(body: &[u8], strip: TextStripFn) -> Vec<u8> {
    let Some(messages) = top_level_field(body, "messages") else {
        return body.to_vec();
    };
    if !messages.is_array() {
        return body.to_vec();
    }
    let mut rw = BodySpanRewriter::new(body);
    messages.each_array_elem(|msg| {
        let Some(content) = msg.first_object_field("content") else {
            return true;
        };
        if content.kind() == SpanKind::String {
            if let Some(text) = content.string_value() {
                let (stripped, changed) = strip(&text);
                if changed {
                    rw.splice_string(content, &stripped);
                }
            }
            return true;
        }
        if content.is_array() {
            rewrite_text_array(&mut rw, content, true, strip);
        }
        true
    });
    rw.finish()
}

fn strip_from_gemini_contents(body: &[u8], strip: TextStripFn) -> Vec<u8> {
    let Some(contents) = top_level_field(body, "contents") else {
        return body.to_vec();
    };
    if !contents.is_array() {
        return body.to_vec();
    }
    let mut rw = BodySpanRewriter::new(body);
    contents.each_array_elem(|content| {
        let Some(parts) = content.first_object_field("parts") else {
            return true;
        };
        if !parts.is_array() {
            return true;
        }
        rewrite_text_array(&mut rw, parts, false, strip);
        true
    });
    rw.finish()
}

fn rewrite_text_array(
    rw: &mut BodySpanRewriter<'_>,
    arr: JsonSpan<'_>,
    require_text_type: bool,
    strip: TextStripFn,
) {
    let mut arr_changed = false;
    let mut first_elem_start = 0usize;
    let mut last_unchanged_end = 0usize;
    let mut unchanged_count = 0usize;
    let mut kept_elems = 0usize;

    arr.each_array_elem(|elem| {
        let Some(text_val) = extract_array_text_node(elem, require_text_type) else {
            keep_array_element(
                rw,
                elem,
                arr_changed,
                &mut first_elem_start,
                &mut last_unchanged_end,
                &mut unchanged_count,
                &mut kept_elems,
            );
            return true;
        };
        let Some(text) = text_val.string_value() else {
            keep_array_element(
                rw,
                elem,
                arr_changed,
                &mut first_elem_start,
                &mut last_unchanged_end,
                &mut unchanged_count,
                &mut kept_elems,
            );
            return true;
        };
        let (stripped, changed) = strip(&text);
        if !changed {
            keep_array_element(
                rw,
                elem,
                arr_changed,
                &mut first_elem_start,
                &mut last_unchanged_end,
                &mut unchanged_count,
                &mut kept_elems,
            );
            return true;
        }
        if !arr_changed {
            rw.begin_array(
                arr.index,
                first_elem_start,
                last_unchanged_end,
                unchanged_count,
            );
            kept_elems = unchanged_count;
            arr_changed = true;
        }
        if stripped.trim().is_empty() {
            return true;
        }
        if kept_elems > 0 {
            rw.buf.push(b',');
        }
        rw.buf
            .extend_from_slice(&rw.body[elem.index..text_val.index]);
        append_message_json_string_no_html_escape(&mut rw.buf, stripped.as_bytes());
        rw.buf.extend_from_slice(
            &rw.body[text_val.index + text_val.raw.len()..elem.index + elem.raw.len()],
        );
        kept_elems += 1;
        true
    });
    if arr_changed {
        rw.buf.push(b']');
        rw.cursor = arr.index + arr.raw.len();
    }
}

fn keep_array_element(
    rw: &mut BodySpanRewriter<'_>,
    elem: JsonSpan<'_>,
    arr_changed: bool,
    first_elem_start: &mut usize,
    last_unchanged_end: &mut usize,
    unchanged_count: &mut usize,
    kept_elems: &mut usize,
) {
    if !arr_changed {
        if *unchanged_count == 0 {
            *first_elem_start = elem.index;
        }
        *last_unchanged_end = elem.index + elem.raw.len();
        *unchanged_count += 1;
        return;
    }
    if *kept_elems > 0 {
        rw.buf.push(b',');
    }
    rw.buf
        .extend_from_slice(&rw.body[elem.index..elem.index + elem.raw.len()]);
    *kept_elems += 1;
}

fn extract_array_text_node<'a>(
    elem: JsonSpan<'a>,
    require_text_type: bool,
) -> Option<JsonSpan<'a>> {
    if !require_text_type {
        let text_val = elem.first_object_field("text")?;
        return (text_val.kind() == SpanKind::String).then_some(text_val);
    }
    if elem.kind() != SpanKind::Object {
        return None;
    }
    // Match Go: require type == "text" and a string `text` field.
    let t = elem.first_object_field("type")?;
    if t.string_value().as_deref() != Some("text") {
        return None;
    }
    let text_val = elem.first_object_field("text")?;
    (text_val.kind() == SpanKind::String).then_some(text_val)
}

struct BodySpanRewriter<'a> {
    body: &'a [u8],
    buf: Vec<u8>,
    cursor: usize,
    changed: bool,
}

impl<'a> BodySpanRewriter<'a> {
    fn new(body: &'a [u8]) -> Self {
        Self {
            body,
            buf: Vec::new(),
            cursor: 0,
            changed: false,
        }
    }

    fn advance_to(&mut self, pos: usize) {
        if !self.changed {
            self.changed = true;
            self.buf = Vec::with_capacity(self.body.len());
        }
        self.buf.extend_from_slice(&self.body[self.cursor..pos]);
        self.cursor = pos;
    }

    fn begin_array(
        &mut self,
        arr_start: usize,
        first_elem_start: usize,
        last_unchanged_end: usize,
        unchanged_count: usize,
    ) {
        self.advance_to(arr_start);
        self.buf.push(b'[');
        if unchanged_count > 0 {
            self.buf
                .extend_from_slice(&self.body[first_elem_start..last_unchanged_end]);
        }
    }

    fn splice_string(&mut self, target: JsonSpan<'_>, value: &str) {
        self.advance_to(target.index);
        append_message_json_string_no_html_escape(&mut self.buf, value.as_bytes());
        self.cursor = target.index + target.raw.len();
    }

    fn finish(mut self) -> Vec<u8> {
        if !self.changed {
            return self.body.to_vec();
        }
        self.buf.extend_from_slice(&self.body[self.cursor..]);
        self.buf
    }
}

/// Append a JSON string literal without HTML escaping (matches Go encoding/json
/// with `SetEscapeHTML(false)`, plus U+FFFD for invalid UTF-8).
pub(crate) fn append_message_json_string_no_html_escape(dst: &mut Vec<u8>, s: &[u8]) {
    dst.push(b'"');
    let mut start = 0usize;
    let mut i = 0usize;
    while i < s.len() {
        let b = s[i];
        if b < 0x80 {
            if b >= 0x20 && b != b'\\' && b != b'"' {
                i += 1;
                continue;
            }
            if start < i {
                dst.extend_from_slice(&s[start..i]);
            }
            append_message_json_escaped_ascii(dst, b);
            i += 1;
            start = i;
            continue;
        }
        match std::str::from_utf8(&s[i..]) {
            Ok(rest) => {
                let ch = rest.chars().next().unwrap_or('\u{FFFD}');
                let size = ch.len_utf8();
                if ch == '\u{2028}' || ch == '\u{2029}' {
                    if start < i {
                        dst.extend_from_slice(&s[start..i]);
                    }
                    dst.extend_from_slice(br"\u202");
                    dst.push(MESSAGE_JSON_HEX_DIGITS[(ch as u32 & 0xf) as usize]);
                    i += size;
                    start = i;
                    continue;
                }
                i += size;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                if valid > 0 {
                    if let Ok(valid_str) = std::str::from_utf8(&s[i..i + valid]) {
                        let ch = valid_str.chars().next().unwrap_or('\u{FFFD}');
                        let size = ch.len_utf8();
                        if ch == '\u{2028}' || ch == '\u{2029}' {
                            if start < i {
                                dst.extend_from_slice(&s[start..i]);
                            }
                            dst.extend_from_slice(br"\u202");
                            dst.push(MESSAGE_JSON_HEX_DIGITS[(ch as u32 & 0xf) as usize]);
                            i += size;
                            start = i;
                        } else {
                            i += size;
                        }
                        continue;
                    }
                }
                if start < i {
                    dst.extend_from_slice(&s[start..i]);
                }
                dst.extend_from_slice(br"\ufffd");
                i += e.error_len().unwrap_or(1).max(1);
                start = i;
            }
        }
    }
    if start < s.len() {
        dst.extend_from_slice(&s[start..]);
    }
    dst.push(b'"');
}

fn append_message_json_escaped_ascii(dst: &mut Vec<u8>, b: u8) {
    match b {
        b'\\' | b'"' => {
            dst.push(b'\\');
            dst.push(b);
        }
        0x08 => dst.extend_from_slice(br"\b"),
        0x0c => dst.extend_from_slice(br"\f"),
        b'\n' => dst.extend_from_slice(br"\n"),
        b'\r' => dst.extend_from_slice(br"\r"),
        b'\t' => dst.extend_from_slice(br"\t"),
        _ => {
            dst.extend_from_slice(br"\u00");
            dst.push(MESSAGE_JSON_HEX_DIGITS[(b >> 4) as usize]);
            dst.push(MESSAGE_JSON_HEX_DIGITS[(b & 0xf) as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::{
        FEEDBACK_FOOTER_PATTERN, LEGACY_ROUTING_MARKER_PREFIX, RESCUE_DETAIL_PREFIX,
        ROUTER_NOTICE_SENTINEL, ROUTING_MARKER_PATTERN,
    };
    use serde_json::Value;

    fn encode_json_string_no_html_escape(s: &str) -> String {
        // serde_json escapes HTML by default for <>&; build via our encoder for expected
        // parity with Go encoding/json SetEscapeHTML(false). Compare against ourselves
        // for ASCII/controls, and against serde for non-HTML cases.
        let mut buf = Vec::new();
        append_message_json_string_no_html_escape(&mut buf, s.as_bytes());
        String::from_utf8(buf).expect("utf8")
    }

    #[test]
    fn append_message_json_string_matches_go_style() {
        let mut all_controls = String::new();
        for b in 0u8..0x20 {
            all_controls.push(b as char);
        }
        let cases = [
            "",
            "answer",
            r#"quotes " and \ backslashes"#,
            "html <tag> & 'single' >= <= &&",
            all_controls.as_str(),
            "line\u{2028}sep and para\u{2029}sep",
            "\u{2063}\u{2060}✦ **Weave Router** → model-a ← model-b ↳ switched: ok",
            "emoji 🚀 and CJK 日本語",
            "del\u{7f}char",
        ];
        for tc in cases {
            let mut got = Vec::new();
            append_message_json_string_no_html_escape(&mut got, tc.as_bytes());
            let got = String::from_utf8(got).unwrap();
            // Round-trip via serde_json Value::String with our expected raw form:
            // must not contain \u003c HTML escapes.
            assert!(!got.contains(r"\u003c"), "html escaped unexpectedly: {got}");
            let parsed: String = serde_json::from_slice(got.as_bytes()).unwrap();
            assert_eq!(parsed, tc, "round-trip mismatch for {tc:?}");
            let _ = encode_json_string_no_html_escape(tc);
        }

        let mut got_invalid = Vec::new();
        append_message_json_string_no_html_escape(
            &mut got_invalid,
            b"invalid utf8: \xff\xfe\xc3\x28\xe2\x28\xa1",
        );
        assert_eq!(
            std::str::from_utf8(&got_invalid).unwrap(),
            r#""invalid utf8: \ufffd\ufffd\ufffd(\ufffd(\ufffd""#
        );
    }

    #[test]
    fn strip_routing_marker_text_matches_regex() {
        let cases = [
            "",
            "plain response",
            &(ROUTER_NOTICE_SENTINEL.to_string() + "**Weave Router** — model-a\n\nanswer"),
            &(ROUTER_NOTICE_SENTINEL.to_string()
                + "**Weave Router** — model-a\n\n"
                + RESCUE_DETAIL_PREFIX
                + "fallback\n\nanswer"),
            &(ROUTER_NOTICE_SENTINEL.to_string() + "**Weave Router** — no double newline"),
            &(LEGACY_ROUTING_MARKER_PREFIX.to_string() + "claude-sonnet-5 · best pick\n\nanswer"),
            &(LEGACY_ROUTING_MARKER_PREFIX.to_string() + "claude-sonnet-5 · trimmed single line"),
            &(ROUTER_NOTICE_SENTINEL.to_string()
                + LEGACY_ROUTING_MARKER_PREFIX
                + "claude-sonnet-5 · trimmed"),
            &format!(
                "prefix {LEGACY_ROUTING_MARKER_PREFIX}m1\n\nmiddle {ROUTER_NOTICE_SENTINEL}m2\n\nsuffix"
            ),
            &(LEGACY_ROUTING_MARKER_PREFIX.to_string()
                + "m1\n\n"
                + RESCUE_DETAIL_PREFIX
                + "rescued\n\nbody"),
        ];
        for tc in cases {
            let want = ROUTING_MARKER_PATTERN.replace_all(tc, "").into_owned();
            let (got, changed) = strip_routing_marker_text(tc);
            assert_eq!(got, want, "input={tc:?}");
            assert_eq!(changed, want != tc, "changed mismatch for input={tc:?}");
        }
    }

    #[test]
    fn strip_feedback_footer_text_matches_regex() {
        let cases = [
            "",
            "plain answer",
            "answer\n\n_Weave Router feedback:_ `/rf +` good · `/rf -` poor",
            "answer\n_Weave Router feedback:_ single newline",
            "answer_Weave Router feedback:_ inline",
            "_Weave Router feedback:_ only footer",
            "first\n\n_Weave Router feedback:_ one\nsecond",
            "first\n\n_Weave Router feedback:_ one\n\n_Weave Router feedback:_ two",
            "\n_Weave Router feedback:_ a\n_Weave Router feedback:_ b\ntail",
            "mentions _Weave Router feedback:_without space",
        ];
        for tc in cases {
            let want = FEEDBACK_FOOTER_PATTERN.replace_all(tc, "").into_owned();
            let (got, changed) = strip_feedback_footer_text(tc);
            assert_eq!(got, want, "input={tc:?}");
            assert_eq!(changed, want != tc, "changed mismatch for input={tc:?}");
        }
    }

    #[test]
    fn strip_messages_and_gemini_escaped_unicode_and_non_mutation() {
        let mut msg_body = br#"{"messages":[{"role":"assistant","content":[{"type":"text","text":"kept <tag>\n\n\u005fWeave Router feedback:_ good"},{"type":"tool_use","id":"t1"}]}]}"#.to_vec();
        let msg_orig = msg_body.clone();
        let out = strip_feedback_footer_from_messages(&msg_body);
        assert_eq!(
            msg_body, msg_orig,
            "caller messages body must not be mutated"
        );
        assert!(serde_json::from_slice::<Value>(&out).is_ok());
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            v["messages"][0]["content"][0]["text"].as_str(),
            Some("kept <tag>")
        );
        assert_eq!(
            v["messages"][0]["content"][1]["type"].as_str(),
            Some("tool_use")
        );
        assert!(!std::str::from_utf8(&out).unwrap().contains(r"\u003c"));

        let mut gem_body =
            r#"{"contents":[{"role":"model","parts":[{"text":"\u2063\u2060\u2063\u2060**Weave Router** — m1\n\n"},{"text":"answer <x>"},{"functionCall":{"name":"read"}}]}]}"#
                .to_string()
                .into_bytes();
        let gem_orig = gem_body.clone();
        let gem_out = strip_routing_marker_from_gemini_contents(&gem_body);
        assert_eq!(gem_body, gem_orig, "caller gemini body must not be mutated");
        assert!(serde_json::from_slice::<Value>(&gem_out).is_ok());
        let g: Value = serde_json::from_slice(&gem_out).unwrap();
        let parts = g["contents"][0]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["text"].as_str(), Some("answer <x>"));
        assert_eq!(parts[1]["functionCall"]["name"].as_str(), Some("read"));

        // Silence unused mut warnings if clippy is strict about the clones above.
        let _ = (&mut msg_body, &mut gem_body);
    }

    #[test]
    fn clean_body_returns_identical_bytes() {
        let body = br#"{"messages":[{"role":"user","content":"hello"}]}"#;
        let out = strip_routing_marker_from_messages(body);
        assert_eq!(out, body);
        let out2 = strip_feedback_footer_from_messages(body);
        assert_eq!(out2, body);
    }
}
