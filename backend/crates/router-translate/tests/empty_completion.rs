//! Integration coverage for buffered empty-completion validation
//! (upstream `empty_completion_test.go` / `85d0be03e074` + #3295 classification).

use router_translate::{
    chat_completion_has_usable_output, chat_message_has_usable_output,
    classify_buffered_chat_completion, validate_buffered_translated_completion,
    BufferedFinalizeError, BufferedTranslatedCompletion, EmptyCompletionError,
    UPSTREAM_EMPTY_COMPLETION_TYPE,
};

#[test]
fn buffered_empty_validation_matches_finalize_status_matrix() {
    for status in [0_u16, 200, 201, 302, 429] {
        let mut buf = BufferedTranslatedCompletion::new();
        buf.set_status_code(status);
        buf.write_all(br#"{"choices":[{"message":{"content":null},"finish_reason":"stop"}]}"#);
        let precheck = buf.validate();
        if status >= 400 {
            assert!(precheck.is_ok(), "status {status}");
        } else {
            let err = precheck.expect_err("empty success-class body");
            assert_eq!(err, EmptyCompletionError::openai());
            assert!(err.body.contains(UPSTREAM_EMPTY_COMPLETION_TYPE));
        }
    }
}

#[test]
fn healthy_buffered_body_passes() {
    let body =
        br#"{"choices":[{"message":{"role":"assistant","content":"answer"},"finish_reason":"stop"}]}"#;
    assert!(chat_completion_has_usable_output(body));
    assert!(validate_buffered_translated_completion(body, 200, false, false).is_ok());
    assert!(validate_buffered_translated_completion(body, 201, false, false).is_ok());
    let classified = classify_buffered_chat_completion(body);
    assert!(!classified.has_parse_error());
    assert!(classified.empty_error().is_none());
    assert!(chat_message_has_usable_output(
        classified
            .root()
            .and_then(|r| r.pointer("/choices/0/message"))
    ));
}

#[test]
fn buffered_invalid_json_fails_only_at_finalize() {
    let mut buf = BufferedTranslatedCompletion::new();
    buf.set_status_code(200);
    buf.write_all(br#"{"choices":["#);
    assert!(buf.validate().is_ok());
    assert_eq!(
        buf.finalize_check().expect_err("invalid JSON"),
        BufferedFinalizeError::InvalidJson
    );
}

#[test]
fn buffered_classification_tracks_writes_and_reset() {
    let mut buf = BufferedTranslatedCompletion::new();
    buf.set_status_code(200);
    buf.write_all(br#"{"choices":["#);
    assert!(buf.validate().is_ok());
    buf.write_all(br#"{"message":{"content":null}}]}"#);
    assert!(buf
        .validate()
        .expect_err("empty")
        .is_upstream_empty_completion());
    buf.reset_attempt();
    assert!(buf.validate().is_ok());
    buf.set_status_code(201);
    buf.write_all(br#"{"choices":[{"message":{"content":"retry answer"}}]}"#);
    assert!(buf.validate().is_ok());
    assert!(buf.finalize_check().is_ok());
}
