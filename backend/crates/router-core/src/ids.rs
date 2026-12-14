//! Newtypes for provider and model identifiers.
//!
//! Illegal mixes (e.g. treating a provider name as a model id) become type
//! errors. Wire format stays a plain JSON string via `serde(transparent)`.

use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;

use serde::{Deserialize, Serialize};

/// Upstream provider identifier (e.g. `openai`, `anthropic`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProviderId(String);

impl ProviderId {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Default for ProviderId {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl From<&str> for ProviderId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for ProviderId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&String> for ProviderId {
    fn from(value: &String) -> Self {
        Self::new(value.clone())
    }
}

impl AsRef<str> for ProviderId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for ProviderId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl Deref for ProviderId {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<str> for ProviderId {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ProviderId {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for ProviderId {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<ProviderId> for str {
    fn eq(&self, other: &ProviderId) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<ProviderId> for &str {
    fn eq(&self, other: &ProviderId) -> bool {
        *self == other.as_str()
    }
}

/// Catalog / upstream model identifier (e.g. `gpt-4.1-mini`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModelId(String);

impl ModelId {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Default for ModelId {
    fn default() -> Self {
        Self::new(String::new())
    }
}

impl From<&str> for ModelId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for ModelId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&String> for ModelId {
    fn from(value: &String) -> Self {
        Self::new(value.clone())
    }
}

impl AsRef<str> for ModelId {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for ModelId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl Deref for ModelId {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}

impl fmt::Display for ModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<str> for ModelId {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ModelId {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for ModelId {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<ModelId> for str {
    fn eq(&self, other: &ModelId) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<ModelId> for &str {
    fn eq(&self, other: &ModelId) -> bool {
        *self == other.as_str()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_and_model_are_distinct_types() {
        let provider = ProviderId::new("openai");
        let model = ModelId::new("gpt-4.1-mini");
        assert_eq!(provider.as_str(), "openai");
        assert_eq!(model.as_str(), "gpt-4.1-mini");
        // Compile-time: cannot assign ProviderId to ModelId without conversion.
        let _also_model: ModelId = ModelId::from(model.as_str());
        assert_ne!(provider.as_str(), model.as_str());
    }

    #[test]
    fn serde_round_trips_as_plain_strings() {
        let provider = ProviderId::new("anthropic");
        let model = ModelId::new("claude-sonnet-4-5");
        let p = serde_json::to_string(&provider).unwrap();
        let m = serde_json::to_string(&model).unwrap();
        assert_eq!(p, "\"anthropic\"");
        assert_eq!(m, "\"claude-sonnet-4-5\"");
        assert_eq!(serde_json::from_str::<ProviderId>(&p).unwrap(), provider);
        assert_eq!(serde_json::from_str::<ModelId>(&m).unwrap(), model);
    }

    #[test]
    fn partial_eq_with_str_literals() {
        assert_eq!(ProviderId::new("openai"), "openai");
        assert_eq!(ModelId::new("gpt-4.1-mini"), "gpt-4.1-mini");
        assert_eq!("openai", ProviderId::new("openai"));
    }
}
