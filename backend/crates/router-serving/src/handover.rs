//! Model-switch handover summary truncation (upstream proxy #3317).
//!
//! When a summarizer response is cut off by `max_tokens` or
//! `model_context_window_exceeded`, keep the full conversation history instead
//! of rewriting the envelope with a truncated summary.

use thiserror::Error;

/// Anthropic stop reasons that mean the summary was truncated mid-generation.
pub const TRUNCATED_STOP_REASONS: &[&str] = &["max_tokens", "model_context_window_exceeded"];

/// True when `stop_reason` indicates a truncated summary that must not rewrite history.
#[must_use]
pub fn summary_truncated_stop_reason(reason: &str) -> bool {
    TRUNCATED_STOP_REASONS.contains(&reason)
}

/// Outcome of evaluating a handover summarizer response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoverSummaryOutcome {
    /// Assistant summary text to inject when not falling back.
    pub summary: String,
    /// When true, leave history unchanged (truncated or unusable summary).
    pub fallback_to_full_history: bool,
}

/// Errors from evaluating a summarizer response body.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HandoverSummaryError {
    /// Summarizer returned no assistant text.
    #[error("handover: empty summary")]
    EmptySummary,
    /// Summarizer hit a truncation stop reason; caller must keep full history.
    #[error("handover: summary truncated by {0}")]
    Truncated(String),
}

/// Evaluate a summarizer response for handover rewrite vs full-history fallback.
///
/// Upstream `summaryFromResponse`: empty text → empty error; truncated stop
/// reasons → truncated error (caller sets `FallbackToFullHistory`); otherwise
/// the summary text is used.
pub fn evaluate_summary_response(
    stop_reason: Option<&str>,
    summary_text: &str,
) -> Result<HandoverSummaryOutcome, HandoverSummaryError> {
    let text = summary_text.trim();
    if text.is_empty() {
        return Err(HandoverSummaryError::EmptySummary);
    }
    if let Some(reason) = stop_reason {
        if summary_truncated_stop_reason(reason) {
            return Err(HandoverSummaryError::Truncated(reason.to_string()));
        }
    }
    Ok(HandoverSummaryOutcome {
        summary: text.to_string(),
        fallback_to_full_history: false,
    })
}

/// Map a summarizer evaluation into the run outcome used by handover callers.
///
/// Truncation errors become `fallback_to_full_history = true` without propagating
/// as a hard failure (matches upstream `ModelSwitchSummary.Run` behavior).
#[must_use]
pub fn handover_run_outcome(
    result: Result<HandoverSummaryOutcome, HandoverSummaryError>,
) -> HandoverSummaryOutcome {
    match result {
        Ok(outcome) => outcome,
        Err(HandoverSummaryError::Truncated(_)) => HandoverSummaryOutcome {
            summary: String::new(),
            fallback_to_full_history: true,
        },
        Err(HandoverSummaryError::EmptySummary) => HandoverSummaryOutcome {
            summary: String::new(),
            fallback_to_full_history: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_stop_reasons_are_detected() {
        assert!(summary_truncated_stop_reason("max_tokens"));
        assert!(summary_truncated_stop_reason(
            "model_context_window_exceeded"
        ));
        assert!(!summary_truncated_stop_reason("end_turn"));
        assert!(!summary_truncated_stop_reason("stop_sequence"));
    }

    #[test]
    fn preserves_history_on_summary_cutoff() {
        let cases = [
            ("max_tokens", true),
            ("model_context_window_exceeded", true),
            ("end_turn", false),
            ("stop_sequence", false),
        ];
        for (reason, fallback) in cases {
            let evaluated = evaluate_summary_response(Some(reason), "Refactor in progress");
            let outcome = handover_run_outcome(evaluated.clone());
            if fallback {
                assert!(
                    matches!(evaluated, Err(HandoverSummaryError::Truncated(_))),
                    "{reason}: expected truncated error"
                );
                assert!(outcome.fallback_to_full_history, "{reason}");
                assert!(outcome.summary.is_empty(), "{reason}");
            } else {
                let ok = evaluated.expect("summary ok");
                assert!(!ok.fallback_to_full_history, "{reason}");
                assert_eq!(ok.summary, "Refactor in progress");
                assert!(!outcome.fallback_to_full_history);
            }
        }
    }

    #[test]
    fn empty_summary_falls_back() {
        assert_eq!(
            evaluate_summary_response(Some("end_turn"), "  "),
            Err(HandoverSummaryError::EmptySummary)
        );
        let outcome = handover_run_outcome(evaluate_summary_response(None, ""));
        assert!(outcome.fallback_to_full_history);
    }
}
