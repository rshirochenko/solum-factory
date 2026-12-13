use crate::error::HmmError;
use router_core::Candidates;
use tracing::debug;

/// Pick the first eligible candidate (placeholder until scoring lands).
///
/// # Errors
/// Returns [`HmmError::NoCandidates`] when the candidate set is empty.
pub fn select_arm(candidates: &Candidates) -> Result<String, HmmError> {
    debug!(count = candidates.models.len(), "hmm select_arm");
    candidates
        .models
        .first()
        .cloned()
        .ok_or(HmmError::NoCandidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_first_candidate() {
        let candidates = Candidates {
            models: vec!["model-a".into(), "model-b".into()],
            ..Candidates::default()
        };
        assert_eq!(select_arm(&candidates).unwrap(), "model-a");
    }

    #[test]
    fn empty_candidates_error() {
        let candidates = Candidates::default();
        assert!(matches!(
            select_arm(&candidates),
            Err(HmmError::NoCandidates)
        ));
    }
}
