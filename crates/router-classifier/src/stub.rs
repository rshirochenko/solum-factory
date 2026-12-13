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
        assert_eq!(facts.task_domain, "baseline");
        assert_eq!(facts.complexity, crate::ComplexityTier::Low);
        assert!((facts.confidence - 1.0).abs() < f64::EPSILON);
    }
}
