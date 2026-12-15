//! Integration coverage for buffered empty-completion validation
//! (upstream `empty_completion_test.go` / `85d0be03e074`).

use router_translate::{
    chat_completion_has_usable_output, validate_buffered_translated_completion,
    BufferedTranslatedCompletion, EmptyCompletionError, UPSTREAM_EMPTY_COMPLETION_TYPE,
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
}
