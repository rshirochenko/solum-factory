use thiserror::Error;

use crate::json_object::NotJsonObjectError;
use crate::schema_inline::{GeminiSchemaIncompatible, SchemaInlineBudgetExceeded};

/// Translation failures.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TranslateError {
    #[error("unsupported shape: {0}")]
    Unsupported(String),
    #[error("invalid json: {0}")]
    InvalidJson(String),
    #[error("missing field: {0}")]
    MissingField(String),
    #[error(transparent)]
    NotJsonObject(#[from] NotJsonObjectError),
    #[error(transparent)]
    SchemaInlineBudgetExceeded(#[from] SchemaInlineBudgetExceeded),
    #[error(transparent)]
    GeminiSchemaIncompatible(#[from] GeminiSchemaIncompatible),
}

impl TranslateError {
    /// True when tool `$ref` expansion exceeded its budget (client 400).
    pub fn is_schema_inline_budget(&self) -> bool {
        matches!(self, Self::SchemaInlineBudgetExceeded(_))
            || matches!(self, Self::GeminiSchemaIncompatible(e) if e.is_budget())
    }

    /// True when the schema cannot be represented for Gemini native rescue.
    pub fn is_intrinsically_incompatible(&self) -> bool {
        matches!(self, Self::GeminiSchemaIncompatible(_))
    }
}
