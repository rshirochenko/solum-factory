//! Managed provider allow/deny policy for automatic routing projection.

use std::collections::HashSet;

/// Policy that denies selected managed providers (Solum: OpenRouter).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderPolicy {
    pub denied: HashSet<String>,
}

impl ProviderPolicy {
    /// Self-hosted managed policy: deny OpenRouter fallback bindings.
    pub fn managed() -> Self {
        Self {
            denied: HashSet::from(["openrouter".to_string()]),
        }
    }

    pub fn allows(&self, provider: &str) -> bool {
        !self.denied.contains(provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_denies_openrouter_and_allows_self_hosted() {
        let policy = ProviderPolicy::managed();
        assert!(!policy.allows("openrouter"));
        assert!(policy.allows("openai"));
        assert!(policy.allows("anthropic"));
        // Empty default policy must not match managed (kills Default::default() mutant).
        assert!(ProviderPolicy::default().allows("openrouter"));
    }
}
