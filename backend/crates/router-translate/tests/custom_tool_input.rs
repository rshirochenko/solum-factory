//! Integration coverage for custom-tool argument decode (upstream #3241).
//!
//! Mirrors `custom_tool_input_internal_test.go` plus the ResponsesWriter
//! rejection surface: null `{"input":null}` must stay a typed
//! `CustomToolArgumentsError` and must not be treated as the string `"null"`.

use router_translate::custom_tool_input;

#[test]
fn rejects_null_custom_tool_input_object() {
    let err = custom_tool_input(r#"{"input":null}"#).expect_err("null input");
    assert_eq!(err.detail(), "input must be a string, got null");
    assert!(err.to_string().starts_with("decode custom tool arguments:"));
}

#[test]
fn string_null_still_accepted() {
    let input = custom_tool_input(r#"{"input":"null"}"#).expect("string null");
    assert_eq!(input, "null");
}

#[test]
fn bare_json_null_preserved() {
    let input = custom_tool_input("null").expect("bare null");
    assert_eq!(input, "null");
}

#[test]
fn typed_errors_for_malformed_wrappers() {
    for arguments in [
        r#"{"input":"a","extra":"b"}"#,
        r#"{"other":"a"}"#,
        r#"{"input":1}"#,
        r#"{"input":null}"#,
    ] {
        let err = custom_tool_input(arguments).expect_err(arguments);
        assert!(
            err.to_string().starts_with("decode custom tool arguments:"),
            "arguments={arguments} err={err}"
        );
    }
}
