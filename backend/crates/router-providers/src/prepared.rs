//! Prepared upstream body checks (duplicate top-level `model`, etc.).
//!
//! Mirrors weave-os/router `ValidatePreparedTarget` duplicate-model guard
//! (`91ca3231ecfd`).

use router_translate::count_top_level_key;
use thiserror::Error;

/// Prepared request does not match the planned upstream target.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct TargetMismatchError(pub String);

impl TargetMismatchError {
    pub fn duplicate_model(provider: &str, catalog_id: &str) -> Self {
        Self(format!(
            "prepared request does not match plan target: duplicate top-level model key for target {provider}/{catalog_id}"
        ))
    }
}

/// Reject prepared JSON bodies that carry more than one top-level `model` key.
pub fn validate_prepared_model_key(
    body: &[u8],
    provider: &str,
    catalog_id: &str,
) -> Result<(), TargetMismatchError> {
    match count_top_level_key(body, "model") {
        Some(n) if n > 1 => Err(TargetMismatchError::duplicate_model(provider, catalog_id)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_single_model() {
        assert!(validate_prepared_model_key(
            br#"{"model":"gpt-5-mini","messages":[]}"#,
            "openai",
            "gpt-5-mini"
        )
        .is_ok());
    }

    #[test]
    fn rejects_duplicate_model() {
        let err = validate_prepared_model_key(
            br#"{"model":"gpt-5-mini","model":"gpt-5.4","messages":[]}"#,
            "openai",
            "gpt-5-mini",
        )
        .unwrap_err();
        assert!(err.to_string().contains("duplicate top-level model"));
    }
}
