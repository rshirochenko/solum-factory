use crate::error::ClassifierError;
use serde::{Deserialize, Serialize};

/// Facts produced by a classifier; never picks a model.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClassificationFacts {
    pub cluster: Option<String>,
    pub complexity: Option<String>,
}

/// Pluggable classifier surface (in-process stub today; optional HTTP later).
pub trait ClassifierClient: Send + Sync {
    /// Classify a prompt into routing facts.
    ///
    /// # Errors
    /// Returns [`ClassifierError`] when classification cannot complete.
    fn classify(&self, prompt: &str) -> Result<ClassificationFacts, ClassifierError>;
}
