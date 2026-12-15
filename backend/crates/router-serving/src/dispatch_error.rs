//! Classify translate / schema-limit failures for ingress responses.
//!
//! Mirrors weave-os/router `ClassifyDispatchError` schema-budget branch
//! (`91ca3231ecfd`): tool schema limits are classified before generic Gemini
//! incompatibility.

use router_translate::TranslateError;

/// Ingress-facing dispatch error classes (Solum subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchErrorKind {
    /// Tool `$ref` expansion exceeded budget → HTTP 400.
    ToolSchemaTooLarge,
    /// Schema intrinsically incompatible with Gemini native rescue.
    RoutedModelIncompatible,
    /// Other translate failure.
    Translate,
}

/// Classification result for a [`TranslateError`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchErrorClass {
    pub kind: DispatchErrorKind,
    pub status: u16,
    pub message: &'static str,
    pub log_message: &'static str,
}

/// Classify a translate error the way upstream proxy dispatch does.
pub fn classify_translate_error(err: &TranslateError) -> DispatchErrorClass {
    if err.is_schema_inline_budget() {
        return DispatchErrorClass {
            kind: DispatchErrorKind::ToolSchemaTooLarge,
            status: 400,
            message: "Tool schema is too large after $ref expansion.",
            log_message: "Rejected request: tool schema $ref expansion exceeded budget",
        };
    }
    if err.is_intrinsically_incompatible() {
        return DispatchErrorClass {
            kind: DispatchErrorKind::RoutedModelIncompatible,
            status: 400,
            message: "Routed model cannot represent this request schema.",
            log_message: "Translation intrinsically incompatible with routed model",
        };
    }
    DispatchErrorClass {
        kind: DispatchErrorKind::Translate,
        status: 400,
        message: "Request translation failed.",
        log_message: "Translation failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_translate::SchemaInlineBudgetExceeded;

    #[test]
    fn schema_budget_classified_before_incompatible() {
        let err = TranslateError::from(SchemaInlineBudgetExceeded);
        let class = classify_translate_error(&err);
        assert_eq!(class.kind, DispatchErrorKind::ToolSchemaTooLarge);
        assert_eq!(class.status, 400);
        assert!(class.message.contains("too large"));
    }
}
