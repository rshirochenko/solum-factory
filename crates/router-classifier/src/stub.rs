use crate::client::{ClassificationFacts, ClassifierClient};
use crate::error::ClassifierError;
use tracing::debug;

/// Always returns fixed baseline facts.
#[derive(Debug, Default, Clone, Copy)]
pub struct StubClassifier;

impl ClassifierClient for StubClassifier {
    fn classify(&self, prompt: &str) -> Result<ClassificationFacts, ClassifierError> {
        debug!(prompt_len = prompt.len(), "stub classifier invoked");
        Ok(ClassificationFacts {
            cluster: Some("baseline".to_string()),
            complexity: Some("default".to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_returns_baseline_facts() {
        let facts = StubClassifier
            .classify("hello")
            .expect("stub should succeed");
        assert_eq!(facts.cluster.as_deref(), Some("baseline"));
        assert_eq!(facts.complexity.as_deref(), Some("default"));
    }
}
