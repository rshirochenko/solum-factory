use thiserror::Error;

use crate::json_object::NotJsonObjectError;
use crate::openai_stream_error::OpenAiStreamFailure;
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
    #[error("openai chat stream upstream failure (HTTP {status})")]
    OpenAiStreamFailure {
        status: u16,
        /// Anthropic-shaped error JSON for clients that already received stream output.
        anthropic_error_json: String,
    },
}

impl TranslateError {
    /// Build from detected in-band OpenAI stream failure.
    #[must_use]
    pub fn open_ai_stream_failure(failure: OpenAiStreamFailure) -> Self {
        Self::OpenAiStreamFailure {
            status: failure.status,
            anthropic_error_json: failure.anthropic_error_json,
        }
    }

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
