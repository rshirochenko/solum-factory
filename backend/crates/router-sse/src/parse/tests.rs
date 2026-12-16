use super::*;

#[test]
fn parses_lf_and_crlf_frames() {
    let mut p = SseParser::new();
    let frames = p
        .push(b"event: message_start\ndata: {\"a\":1}\n\n")
        .unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].event.as_deref(), Some("message_start"));
    assert_eq!(frames[0].data, "{\"a\":1}");

    let frames = p.push(b"data: hello\r\n\r\ndata: [DONE]\r\n\r\n").unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].data, "hello");
    assert!(frames[1].is_done());
}

#[test]
fn splits_across_chunk_boundaries() {
    let mut p = SseParser::new();
    assert!(p.push(b"data: hel").unwrap().is_empty());
    assert!(p.push(b"lo\n").unwrap().is_empty());
    let frames = p.push(b"\ndata: [DO").unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].data, "hello");
    let frames = p.push(b"NE]\n\n").unwrap();
    assert_eq!(frames.len(), 1);
    assert!(frames[0].is_done());
}

#[test]
fn joins_multiline_data() {
    let mut p = SseParser::new();
    let frames = p.push(b"data: {\"a\":\ndata: 1}\n\n").unwrap();
    assert_eq!(frames[0].data, "{\"a\":\n1}");
}

#[test]
fn preserves_comments() {
    let mut p = SseParser::new();
    let frames = p.push(b": keepalive\n\n").unwrap();
    assert!(frames[0].is_comment_only());
    assert_eq!(frames[0].comments, vec!["keepalive".to_string()]);
}

#[test]
fn strips_only_one_leading_space_on_fields() {
    // proptest: encode(" ") / comment " " must round-trip (SSE strips one U+0020 only).
    let bytes = encode_frame(Some(" "), "");
    let mut p = SseParser::new();
    let frames = p.push(&bytes).unwrap();
    assert_eq!(frames[0].event.as_deref(), Some(" "));
    assert_eq!(frames[0].data, "");

    let comment_bytes = encode_comment(" ");
    let frames = p.push(&comment_bytes).unwrap();
    assert_eq!(frames[0].comments, vec![" ".to_string()]);
}

#[test]
fn utf8_split_across_chunks() {
    let mut p = SseParser::new();
    // "é" is c3 a9
    assert!(p.push(b"data: caf\xc3").unwrap().is_empty());
    let frames = p.push(b"\xa9\n\n").unwrap();
    assert_eq!(frames[0].data, "café");
}

#[test]
fn finish_accepts_done_without_blank_line() {
    let mut p = SseParser::new();
    assert!(p.push(b"data: [DONE]").unwrap().is_empty());
    let frame = p.finish().unwrap().expect("done");
    assert!(frame.is_done());
}

#[test]
fn finish_accepts_complete_json_without_blank_line() {
    // `[DONE]` also matches looks_complete_json (`[...]`), so ||→&& survives on DONE alone.
    // A bare object is is_done=false and looks_complete_json=true — kills that mutant.
    let mut p = SseParser::new();
    assert!(p
        .push(b"data: {\"type\":\"message_stop\"}")
        .unwrap()
        .is_empty());
    let frame = p.finish().unwrap().expect("json frame");
    assert!(!frame.is_done());
    assert_eq!(frame.data, "{\"type\":\"message_stop\"}");
}

#[test]
fn finish_holds_incomplete_payload() {
    let mut p = SseParser::new();
    assert!(p.push(b"data: not-json-yet").unwrap().is_empty());
    assert!(p.finish().unwrap().is_none());
    assert!(p.pending_len() > 1);
    p.reset();
    assert_eq!(p.pending_len(), 0);
}

#[test]
fn finish_holds_incomplete_json_object_and_array() {
    // Opening brace/bracket without a matching close must not look complete
    // (kills looks_complete_json brace mutants that treat any `{`/`[` as done).
    let mut obj = SseParser::new();
    assert!(obj.push(b"data: {\"type\":\"partial\"").unwrap().is_empty());
    assert!(obj.finish().unwrap().is_none());
    assert!(obj.pending_len() > 0);

    let mut arr = SseParser::new();
    assert!(arr.push(b"data: [1,2").unwrap().is_empty());
    assert!(arr.finish().unwrap().is_none());
    assert!(arr.pending_len() > 0);

    // Balanced braces finish as complete JSON.
    let mut done = SseParser::new();
    assert!(done.push(b"data: {\"ok\":true}").unwrap().is_empty());
    let frame = done.finish().unwrap().expect("complete object");
    assert_eq!(frame.data, "{\"ok\":true}");
}

#[test]
fn is_done_and_comment_only_are_exclusive() {
    let mut p = SseParser::new();
    let done = p.push(b"data: [DONE]\n\n").unwrap();
    assert!(done[0].is_done());
    assert!(!done[0].is_comment_only());

    let comment = p.push(b": ping\n\n").unwrap();
    assert!(comment[0].is_comment_only());
    assert!(!comment[0].is_done());

    // Comments plus data must not count as comment-only (kills && → ||).
    let mixed = p.push(b": note\ndata: hello\n\n").unwrap();
    assert!(!mixed[0].is_comment_only());
    assert_eq!(mixed[0].data, "hello");
    assert_eq!(mixed[0].comments, vec!["note".to_string()]);

    // Event with empty data and comments is still not comment-only.
    let evented = p.push(b": note\nevent: ping\ndata:\n\n").unwrap();
    // data: with empty value yields empty data string; event is set.
    assert!(evented[0].event.is_some());
    assert!(!evented[0].is_comment_only());
}

#[test]
fn encode_roundtrip_event() {
    let bytes = encode_frame(Some("message_stop"), "{\"type\":\"message_stop\"}");
    let mut p = SseParser::new();
    let frames = p.push(&bytes).unwrap();
    assert_eq!(frames[0].event.as_deref(), Some("message_stop"));
    assert_eq!(frames[0].data, "{\"type\":\"message_stop\"}");
}

#[test]
fn field_value_strips_only_one_leading_space() {
    assert_eq!(sse_field_value(" hello"), "hello");
    assert_eq!(sse_field_value("  hello"), " hello");
    assert_eq!(sse_field_value("\thello"), "\thello");
    // Former bug: trim_start() collapsed both spaces on event/comment lines.
    let mut p = SseParser::new();
    let frames = p.push(b"event:  spaced\n:  pad\ndata:  x\n\n").unwrap();
    assert_eq!(frames[0].event.as_deref(), Some(" spaced"));
    assert_eq!(frames[0].comments, vec![" pad".to_string()]);
    assert_eq!(frames[0].data, " x");
}

#[test]
fn parse_json_event_extracts_event_type_and_data() {
    let parsed = parse_json_event(b"event: content_block_delta\ndata: {\"type\":\"text\"}");
    assert_eq!(parsed.event_type, "content_block_delta");
    assert_eq!(parsed.data.as_deref(), Some("{\"type\":\"text\"}"));
}

#[test]
fn parse_json_event_no_event_line_leaves_event_type_empty() {
    let parsed = parse_json_event(b"data: {\"ok\":true}");
    assert!(parsed.event_type.is_empty());
    assert_eq!(parsed.data.as_deref(), Some("{\"ok\":true}"));
}

#[test]
fn parse_event_multiline_data_returns_only_first_line() {
    // Legacy first-line-only helper still pins the documented behavior.
    let parsed = parse_event(b"event: message\ndata: first-line\ndata: second-line");
    assert_eq!(parsed.event_type, "message");
    assert_eq!(parsed.data.as_deref(), Some("first-line"));
}

#[test]
fn parse_json_event_joins_multiline_data_and_trims() {
    let parsed =
        parse_json_event(b"event: message\r\ndata: {\"type\":\"message\",\r\ndata: \"index\":1}");
    assert_eq!(parsed.event_type, "message");
    assert_eq!(
        parsed.data.as_deref(),
        Some("{\"type\":\"message\",\n\"index\":1}")
    );
}

#[test]
fn parse_event_with_multiline_data_joins_fields_without_changing_event() {
    const RAW: &str = "event: usage\r\ndata: first\r\ndata:\r\n: comment\r\ndata:  last ";
    let event = RAW.as_bytes();
    let parsed = parse_event_with_multiline_data(event);
    assert_eq!(parsed.event_type, "usage");
    assert_eq!(parsed.data.as_deref(), Some("first\n\n last "));
    assert_eq!(std::str::from_utf8(event).unwrap(), RAW);
}

#[test]
fn parse_event_with_multiline_data_accepts_bare_data_field() {
    const RAW: &str = "data: first\ndata\ndata: last";
    let parsed = parse_event_with_multiline_data(RAW.as_bytes());
    assert_eq!(parsed.data.as_deref(), Some("first\n\nlast"));
}

#[test]
fn parse_json_event_ignores_carriage_return_at_line_end() {
    let parsed = parse_json_event(b"event: message\r\ndata: {}\r");
    assert_eq!(parsed.event_type, "message");
    assert_eq!(parsed.data.as_deref(), Some("{}"));
}

#[test]
fn parse_json_event_empty_event_returns_empty_values() {
    let parsed = parse_json_event(&[]);
    assert!(parsed.event_type.is_empty());
    assert!(parsed.data.is_none());
}

#[test]
fn replace_json_data_rewrites_joined_fields() {
    const RAW: &str = ": data: ignored\r\ndata: old\r\nid: 2\r\ndata\r\nevent: end\r\n\r\n";
    const REPLACEMENT: &str = "{\n  \"ok\":true}";
    let got = replace_json_data(RAW.as_bytes(), REPLACEMENT.as_bytes());
    assert_eq!(
        std::str::from_utf8(&got).unwrap(),
        ": data: ignored\r\nid: 2\r\ndata: {\ndata:   \"ok\":true}\r\nevent: end\r\n\r\n"
    );
    assert_eq!(
        std::str::from_utf8(&replace_json_data(b"data:\t old\n\n", b"new")).unwrap(),
        "data:\t new\n\n"
    );
}

#[test]
fn encode_data_value_prefixes_every_line_ending() {
    assert_eq!(
        std::str::from_utf8(&encode_data_value(b"{\r\"n\":\r\n1\n}")).unwrap(),
        "{\ndata: \"n\":\ndata: 1\ndata: }"
    );
}

#[test]
fn encode_data_value_collapses_crlf_to_one_newline() {
    // `\r\n` must become a single LF (not two). Distinguishes bare-CR vs CRLF.
    assert_eq!(
        std::str::from_utf8(&encode_data_value(b"a\r\nb")).unwrap(),
        "a\ndata: b"
    );
    assert_eq!(
        std::str::from_utf8(&encode_data_value(b"a\rb")).unwrap(),
        "a\ndata: b"
    );
    // CR then CRLF → two newlines.
    assert_eq!(
        std::str::from_utf8(&encode_data_value(b"a\r\r\nb")).unwrap(),
        "a\ndata: \ndata: b"
    );
}

#[test]
fn encode_data_value_trailing_cr_becomes_newline_prefix() {
    // Trailing bare CR must normalize (kills peek/bound mutants that only
    // fire when `\r` is the final byte).
    assert_eq!(
        std::str::from_utf8(&encode_data_value(b"ok\r")).unwrap(),
        "ok\ndata: "
    );
    assert_eq!(
        std::str::from_utf8(&encode_data_value(b"ok\r\n")).unwrap(),
        "ok\ndata: "
    );
    assert_eq!(encode_data_value(b"single"), b"single");
}

#[test]
fn split_next_event_returns_frame_without_blank_line() {
    let buf = b"data: {\"a\":1}\n\ndata: next\n\n";
    let (event, consumed) = split_next_event(buf).expect("first event");
    assert_eq!(event, b"data: {\"a\":1}");
    assert_eq!(consumed, b"data: {\"a\":1}\n\n".len());
    let (event2, consumed2) = split_next_event(&buf[consumed..]).expect("second");
    assert_eq!(event2, b"data: next");
    assert_eq!(consumed2, b"data: next\n\n".len());
    assert!(split_next_event(&buf[consumed + consumed2..]).is_none());
    assert!(split_next_event(b"data: incomplete").is_none());
    assert!(split_next_event(b"").is_none());
}

#[test]
fn split_next_event_handles_crlf_delimiter() {
    let buf = b"event: usage\r\ndata: {}\r\n\r\n";
    let (event, consumed) = split_next_event(buf).expect("crlf event");
    assert_eq!(event, b"event: usage\r\ndata: {}");
    assert_eq!(consumed, buf.len());
    let parsed = parse_event_with_multiline_data(event);
    assert_eq!(parsed.event_type, "usage");
    assert_eq!(parsed.data.as_deref(), Some("{}"));
}

#[test]
fn starts_json_body_trims_ascii_whitespace() {
    assert!(starts_json_body(b"{\"a\":1}"));
    assert!(starts_json_body(b"\n\t [1]"));
    assert!(!starts_json_body(b""));
    assert!(!starts_json_body(b"data: {}"));
    assert!(!starts_json_body(b": keepalive\n"));
}

#[test]
fn missing_tail_delimiter_for_complete_records() {
    assert_eq!(missing_tail_delimiter(b"data: [DONE]"), Some(&b"\n\n"[..]));
    assert_eq!(missing_tail_delimiter(b"data: [DONE]\n"), Some(&b"\n"[..]));
    assert_eq!(
        missing_tail_delimiter(b"data: [DONE]\r\n"),
        Some(&b"\r\n"[..])
    );
    // Already ends with `\n` (even `\n\n`) → upstream still returns `\n`.
    assert_eq!(
        missing_tail_delimiter(b"data: [DONE]\n\n"),
        Some(&b"\n"[..])
    );
    assert!(missing_tail_delimiter(b"data: {\"partial\"").is_none());
    assert!(missing_tail_delimiter(b"").is_none());
    // Complete JSON that is not `[DONE]` — kills `||`→`&&` on
    // `is_done() || looks_complete_json(...)` (needs either arm).
    assert_eq!(
        missing_tail_delimiter(b"data: {\"type\":\"message_stop\"}"),
        Some(&b"\n\n"[..])
    );
}
