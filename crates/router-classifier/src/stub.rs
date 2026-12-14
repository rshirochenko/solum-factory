use async_trait::async_trait;
use tracing::debug;

use crate::client::{ClassificationFacts, ClassifierClient, ClassifyRequest};
use crate::error::ClassifierError;

/// Always returns fixed baseline facts (deterministic stub).
#[derive(Debug, Default, Clone, Copy)]
pub struct StubClassifier;

#[async_trait]
impl ClassifierClient for StubClassifier {
    async fn classify(
        &self,
        request: &ClassifyRequest,
    ) -> Result<ClassificationFacts, ClassifierError> {
        debug!(
            prompt_len = request.prompt.len(),
            messages = request.message_count,
            tools = request.tool_count,
            "stub classifier invoked"
        );
        Ok(ClassificationFacts::baseline())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stub_returns_baseline_facts() {
        let facts = StubClassifier
            .classify(&ClassifyRequest::from_prompt("hello"))
            .await
            .expect("stub should succeed");
        assert_eq!(facts, ClassificationFacts::baseline());
        assert!((facts.cost_sensitivity - 0.55).abs() < f64::EPSILON);
        assert!((facts.latency_sensitivity - 0.55).abs() < f64::EPSILON);
        assert_ne!(facts, ClassificationFacts::default());
    }
}
