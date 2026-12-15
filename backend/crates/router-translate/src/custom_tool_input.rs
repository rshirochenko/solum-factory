//! Decode Codex / Responses custom-tool argument wrappers.
//!
//! Ports `customToolInput` from upstream `internal/translate/responses_codex_types.go`
//! (`weave-os/router@cdb78948788c` / #3241): object wrappers must carry exactly one
//! string `input` field — JSON `null` is rejected (typed error), while the string
//! value `"null"` and bare non-object JSON (`null`, arrays, bools, raw text) still
//! pass through.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use thiserror::Error;

/// Sentinel / typed failure when custom-tool argument wrappers are malformed.
///
/// Mirrors upstream `ErrCustomToolArguments` (`decode custom tool arguments`).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("decode custom tool arguments: {detail}")]
pub struct CustomToolArgumentsError {
    detail: String,
}

impl CustomToolArgumentsError {
    /// Build a typed custom-tool arguments error with the given detail.
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }

    /// Human-readable detail after the sentinel prefix.
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

/// Tool-call cut off by the output token limit (upstream `ErrToolCallTruncated`).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("tool call cut off by the output token limit: {0}")]
pub struct ToolCallTruncatedError(pub CustomToolArgumentsError);

static ARGUMENT_KEY_NAME: LazyLock<Regex> = LazyLock::new(|| {
    // Compile failure is a programmer error in the static pattern.
    #[allow(clippy::unwrap_used)]
    {
        Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,31}$").unwrap()
    }
});

/// Extract the custom-tool input string from model-emitted `arguments`.
///
/// - Invalid JSON / non-object JSON → returned unchanged (or JSON string unquoted).
/// - Object wrappers must contain **exactly** one field named `input` whose value
///   is a JSON string (not `null`, not a number/object/array).
pub fn custom_tool_input(arguments: &str) -> Result<String, CustomToolArgumentsError> {
    if !is_valid_json(arguments) {
        return Ok(arguments.to_owned());
    }
    let trimmed = arguments.trim();
    if !trimmed.starts_with('{') {
        if trimmed.starts_with('"') {
            if let Ok(Value::String(input)) = serde_json::from_str::<Value>(arguments) {
                return Ok(input);
            }
        }
        return Ok(arguments.to_owned());
    }

    let wrapper: Value = serde_json::from_str(arguments)
        .map_err(|err| CustomToolArgumentsError::new(err.to_string()))?;
    let Some(obj) = wrapper.as_object() else {
        return Ok(arguments.to_owned());
    };

    if obj.len() != 1 {
        return Err(CustomToolArgumentsError::new(format!(
            "expected exactly one input field, got keys {}",
            format_argument_key_names(obj.keys())
        )));
    }

    let Some(raw) = obj.get("input") else {
        return Err(CustomToolArgumentsError::new(format!(
            "required string field input is missing, got keys {}",
            format_argument_key_names(obj.keys())
        )));
    };

    match raw {
        Value::Null => Err(CustomToolArgumentsError::new(
            "input must be a string, got null",
        )),
        Value::String(input) => Ok(input.clone()),
        other => Err(CustomToolArgumentsError::new(format!(
            "input must be a string: expected a string, got {other}"
        ))),
    }
}

/// Like [`custom_tool_input`], but wraps decode failures as truncated when the
/// finish reason is `length` (upstream `truncationAwareCustomToolInput`).
pub fn truncation_aware_custom_tool_input(
    arguments: &str,
    finish_reason: &str,
) -> Result<String, TruncationAwareError> {
    match custom_tool_input(arguments) {
        Ok(input) => Ok(input),
        Err(err) if finish_reason == "length" => {
            Err(TruncationAwareError::Truncated(ToolCallTruncatedError(err)))
        }
        Err(err) => Err(TruncationAwareError::Arguments(err)),
    }
}

/// Error from [`truncation_aware_custom_tool_input`].
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TruncationAwareError {
    #[error(transparent)]
    Arguments(#[from] CustomToolArgumentsError),
    #[error(transparent)]
    Truncated(#[from] ToolCallTruncatedError),
}

fn is_valid_json(s: &str) -> bool {
    serde_json::from_str::<Value>(s).is_ok()
}

fn format_argument_key_names<'a, I>(keys: I) -> String
where
    I: Iterator<Item = &'a String>,
{
    // Sort original keys first (upstream `slices.Sorted(maps.Keys)`), then redact
    // unsafe names so display order matches Go (`[code <redacted>]`, not ASCII on
    // the redacted label).
    let mut sorted: Vec<&str> = keys.map(String::as_str).collect();
    sorted.sort_unstable();
    let names: Vec<&str> = sorted
        .into_iter()
        .map(|key| {
            if ARGUMENT_KEY_NAME.is_match(key) {
                key
            } else {
                "<redacted>"
            }
        })
        .collect();
    format!("[{}]", names.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_typed() {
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
        for want in ["", "null", "patch"] {
            let arguments = format!(r#"{{"input":"{want}"}}"#);
            let input = custom_tool_input(&arguments).expect(&arguments);
            assert_eq!(input, want, "arguments={arguments}");
        }
    }

    #[test]
    fn preserves_non_object_arguments() {
        let cases = [
            ("not json", "not json"),
            ("  raw input \n", "  raw input \n"),
            ("[1,2]", "[1,2]"),
            ("true", "true"),
            ("null", "null"),
            (r#""text(1);""#, "text(1);"),
        ];
        for (arguments, want) in cases {
            let input = custom_tool_input(arguments).expect(arguments);
            assert_eq!(input, want, "arguments={arguments}");
        }
    }

    #[test]
    fn error_names_keys_not_values() {
        let cases = [
            ("{}", "expected exactly one input field, got keys []"),
            (
                r#"{"timeout":5,"code":"secret()"}"#,
                "expected exactly one input field, got keys [code timeout]",
            ),
            (
                r#"{"code":"secret()"}"#,
                "required string field input is missing, got keys [code]",
            ),
            (
                r#"{"secret token":"x","code":"y"}"#,
                "expected exactly one input field, got keys [code <redacted>]",
            ),
        ];
        for (arguments, want) in cases {
            let err = custom_tool_input(arguments).expect_err(arguments);
            assert!(
                err.detail().contains(want),
                "arguments={arguments} detail={} want={want}",
                err.detail()
            );
            assert!(
                !err.to_string().contains("secret"),
                "arguments={arguments} leaked value: {err}"
            );
        }
    }

    #[test]
    fn truncation_aware_wraps_on_length() {
        let err = truncation_aware_custom_tool_input(r#"{"input":null}"#, "length")
            .expect_err("null input");
        assert!(matches!(err, TruncationAwareError::Truncated(_)));
        let err = truncation_aware_custom_tool_input(r#"{"input":null}"#, "tool_calls")
            .expect_err("null input");
        assert!(matches!(err, TruncationAwareError::Arguments(_)));
    }
}
