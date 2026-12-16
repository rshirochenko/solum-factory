use std::sync::Arc;

use router_config::ProviderKeys;
use router_translate::{AnthropicMessagesRequest, OpenAiChatRequest};

use crate::anthropic::{AnthropicClient, DEFAULT_ANTHROPIC_BASE_URL};
use crate::client::ProviderClient;
use crate::error::ProviderError;
use crate::openai::{OpenAiClient, DEFAULT_OPENAI_BASE_URL};
use crate::response::ProviderResponse;
use crate::stream::ProviderByteStream;

/// Named provider registry resolving clients + API keys (config/env or BYOK).
#[derive(Clone, Default)]
pub struct ProviderRegistry {
    anthropic: Option<Arc<AnthropicClient>>,
    openai: Option<Arc<OpenAiClient>>,
    /// Optional Google stub slot (not wired for HTTP in this issue).
    google_configured: bool,
    anthropic_api_key: Option<String>,
    openai_api_key: Option<String>,
    google_api_key: Option<String>,
}

impl std::fmt::Debug for ProviderRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderRegistry")
            .field("anthropic", &self.anthropic.is_some())
            .field("openai", &self.openai.is_some())
            .field("google_configured", &self.google_configured)
            .field("has_anthropic_key", &self.anthropic_api_key.is_some())
            .field("has_openai_key", &self.openai_api_key.is_some())
            .field("has_google_key", &self.google_api_key.is_some())
            .finish()
    }
}

impl ProviderRegistry {
    /// Empty registry (no clients / keys) — useful for health-only boots.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Build clients from [`ProviderKeys`] (env-loaded config).
    pub fn from_provider_keys(keys: &ProviderKeys) -> Result<Self, ProviderError> {
        let anthropic_base = keys
            .anthropic_base_url
            .as_deref()
            .unwrap_or(DEFAULT_ANTHROPIC_BASE_URL);
        let openai_base = keys
            .openai_base_url
            .as_deref()
            .unwrap_or(DEFAULT_OPENAI_BASE_URL);

        let anthropic = Some(Arc::new(AnthropicClient::new(anthropic_base)?));
        let openai = Some(Arc::new(OpenAiClient::new(openai_base)?));

        Ok(Self {
            anthropic,
            openai,
            google_configured: keys.google_api_key.is_some(),
            anthropic_api_key: keys.anthropic_api_key.clone(),
            openai_api_key: keys.openai_api_key.clone(),
            google_api_key: keys.google_api_key.clone(),
        })
    }

    /// Test / DI helper: inject pre-built clients and keys.
    pub fn with_clients(
        anthropic: Option<AnthropicClient>,
        openai: Option<OpenAiClient>,
        anthropic_api_key: Option<String>,
        openai_api_key: Option<String>,
    ) -> Self {
        Self {
            anthropic: anthropic.map(Arc::new),
            openai: openai.map(Arc::new),
            google_configured: false,
            anthropic_api_key,
            openai_api_key,
            google_api_key: None,
        }
    }

    /// Whether a named provider client is present.
    pub fn has_provider(&self, name: &str) -> bool {
        match normalize_provider(name) {
            "anthropic" => self.anthropic.is_some(),
            "openai" => self.openai.is_some(),
            "google" | "gemini" => self.google_configured,
            _ => false,
        }
    }

    /// Provider names that have a client and/or API key configured (for admin status).
    pub fn configured_provider_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if self.anthropic.is_some() || self.anthropic_api_key.is_some() {
            names.push("anthropic".to_string());
        }
        if self.openai.is_some() || self.openai_api_key.is_some() {
            names.push("openai".to_string());
        }
        if self.google_configured || self.google_api_key.is_some() {
            names.push("google".to_string());
        }
        names
    }

    /// Resolve the configured API key, preferring a BYOK override when present.
    pub fn resolve_api_key(
        &self,
        provider: &str,
        byok_override: Option<&str>,
    ) -> Result<String, ProviderError> {
        if let Some(key) = byok_override.map(str::trim).filter(|k| !k.is_empty()) {
            return Ok(key.to_string());
        }
        let key = match normalize_provider(provider) {
            "anthropic" => self.anthropic_api_key.as_deref(),
            "openai" => self.openai_api_key.as_deref(),
            "google" | "gemini" => self.google_api_key.as_deref(),
            other => {
                return Err(ProviderError::NotConfigured(format!(
                    "unknown provider '{other}'"
                )))
            }
        };
        key.filter(|k| !k.is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                ProviderError::NotConfigured(format!("missing API key for provider '{provider}'"))
            })
    }

    /// Native OpenAI Responses request (`POST /v1/responses`) with raw JSON.
    pub async fn complete_responses_raw(
        &self,
        provider: &str,
        body: &[u8],
        model: &str,
        byok_override: Option<&str>,
    ) -> Result<ProviderResponse, ProviderError> {
        let api_key = self.resolve_api_key(provider, byok_override)?;
        match normalize_provider(provider) {
            "openai" => {
                let client = self
                    .openai
                    .as_ref()
                    .ok_or_else(|| ProviderError::NotConfigured("openai client".into()))?;
                client.complete_responses_raw(body, model, &api_key).await
            }
            other => Err(ProviderError::Unsupported(format!(
                "native Responses requires openai; got '{other}'"
            ))),
        }
    }

    /// Dispatch a chat completions request to `provider` (`openai` only for now).
    pub async fn complete_chat(
        &self,
        provider: &str,
        request: &OpenAiChatRequest,
        byok_override: Option<&str>,
    ) -> Result<ProviderResponse, ProviderError> {
        let api_key = self.resolve_api_key(provider, byok_override)?;
        match normalize_provider(provider) {
            "openai" => {
                let client = self
                    .openai
                    .as_ref()
                    .ok_or_else(|| ProviderError::NotConfigured("openai client".into()))?;
                client.complete_chat(request, &api_key).await
            }
            "anthropic" => Err(ProviderError::Unsupported(
                "use complete_messages for anthropic".into(),
            )),
            "google" | "gemini" => Err(ProviderError::Unsupported(
                "google provider stub has no HTTP client yet".into(),
            )),
            other => Err(ProviderError::NotConfigured(format!(
                "unknown provider '{other}'"
            ))),
        }
    }

    /// Dispatch an Anthropic Messages request to `provider` (`anthropic` only for now).
    pub async fn complete_messages(
        &self,
        provider: &str,
        request: &AnthropicMessagesRequest,
        byok_override: Option<&str>,
    ) -> Result<ProviderResponse, ProviderError> {
        let api_key = self.resolve_api_key(provider, byok_override)?;
        match normalize_provider(provider) {
            "anthropic" => {
                let client = self
                    .anthropic
                    .as_ref()
                    .ok_or_else(|| ProviderError::NotConfigured("anthropic client".into()))?;
                client.complete_messages(request, &api_key).await
            }
            "openai" => Err(ProviderError::Unsupported(
                "use complete_chat for openai".into(),
            )),
            "google" | "gemini" => Err(ProviderError::Unsupported(
                "google provider stub has no HTTP client yet".into(),
            )),
            other => Err(ProviderError::NotConfigured(format!(
                "unknown provider '{other}'"
            ))),
        }
    }

    /// Unified non-streaming dispatch by provider native format.
    pub async fn complete(
        &self,
        provider: &str,
        format: ProviderFormat<'_>,
        byok_override: Option<&str>,
    ) -> Result<ProviderResponse, ProviderError> {
        match format {
            ProviderFormat::OpenAiChat(req) => {
                self.complete_chat(provider, req, byok_override).await
            }
            ProviderFormat::AnthropicMessages(req) => {
                self.complete_messages(provider, req, byok_override).await
            }
        }
    }

    /// Dispatch a streaming chat completions request to `provider` (`openai`).
    pub async fn stream_chat(
        &self,
        provider: &str,
        request: &OpenAiChatRequest,
        byok_override: Option<&str>,
    ) -> Result<ProviderByteStream, ProviderError> {
        let api_key = self.resolve_api_key(provider, byok_override)?;
        match normalize_provider(provider) {
            "openai" => {
                let client = self
                    .openai
                    .as_ref()
                    .ok_or_else(|| ProviderError::NotConfigured("openai client".into()))?;
                client.stream_chat(request, &api_key).await
            }
            "anthropic" => Err(ProviderError::Unsupported(
                "use stream_messages for anthropic".into(),
            )),
            "google" | "gemini" => Err(ProviderError::Unsupported(
                "google provider stub has no HTTP client yet".into(),
            )),
            other => Err(ProviderError::NotConfigured(format!(
                "unknown provider '{other}'"
            ))),
        }
    }

    /// Dispatch a streaming Anthropic Messages request to `provider` (`anthropic`).
    pub async fn stream_messages(
        &self,
        provider: &str,
        request: &AnthropicMessagesRequest,
        byok_override: Option<&str>,
    ) -> Result<ProviderByteStream, ProviderError> {
        let api_key = self.resolve_api_key(provider, byok_override)?;
        match normalize_provider(provider) {
            "anthropic" => {
                let client = self
                    .anthropic
                    .as_ref()
                    .ok_or_else(|| ProviderError::NotConfigured("anthropic client".into()))?;
                client.stream_messages(request, &api_key).await
            }
            "openai" => Err(ProviderError::Unsupported(
                "use stream_chat for openai".into(),
            )),
            "google" | "gemini" => Err(ProviderError::Unsupported(
                "google provider stub has no HTTP client yet".into(),
            )),
            other => Err(ProviderError::NotConfigured(format!(
                "unknown provider '{other}'"
            ))),
        }
    }

    /// Whether an Anthropic credential is reachable (config key or BYOK override).
    pub fn anthropic_credential_reachable(&self, byok_override: Option<&str>) -> bool {
        self.resolve_api_key("anthropic", byok_override).is_ok() && self.anthropic.is_some()
    }

    /// `POST /v1/messages/count_tokens` via the Anthropic client.
    pub async fn count_tokens(
        &self,
        body: &[u8],
        byok_override: Option<&str>,
    ) -> Result<ProviderResponse, ProviderError> {
        let api_key = self.resolve_api_key("anthropic", byok_override)?;
        let client = self
            .anthropic
            .as_ref()
            .ok_or_else(|| ProviderError::NotConfigured("anthropic client".into()))?;
        client.count_tokens(body, &api_key).await
    }

    /// Anthropic HTTP passthrough (models listing / model lookup).
    pub async fn anthropic_passthrough(
        &self,
        method: http::Method,
        path: &str,
        raw_path: Option<&str>,
        query: Option<&str>,
        body: Option<&[u8]>,
        byok_override: Option<&str>,
    ) -> Result<ProviderResponse, ProviderError> {
        let api_key = self.resolve_api_key("anthropic", byok_override)?;
        let client = self
            .anthropic
            .as_ref()
            .ok_or_else(|| ProviderError::NotConfigured("anthropic client".into()))?;
        client
            .passthrough(method, path, raw_path, query, body, &api_key)
            .await
    }
}

/// Native request payload for [`ProviderRegistry::complete`].
#[derive(Debug)]
pub enum ProviderFormat<'a> {
    OpenAiChat(&'a OpenAiChatRequest),
    AnthropicMessages(&'a AnthropicMessagesRequest),
}

fn normalize_provider(name: &str) -> &str {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("anthropic") {
        "anthropic"
    } else if trimmed.eq_ignore_ascii_case("openai") {
        "openai"
    } else if trimmed.eq_ignore_ascii_case("google") || trimmed.eq_ignore_ascii_case("gemini") {
        "google"
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_config::ProviderKeys;

    #[test]
    fn from_provider_keys_sets_base_urls() {
        let keys = ProviderKeys {
            openai_api_key: Some("sk-o".into()),
            openai_base_url: Some("http://openai.test".into()),
            anthropic_api_key: Some("sk-a".into()),
            anthropic_base_url: Some("http://anthropic.test".into()),
            ..Default::default()
        };
        let registry = ProviderRegistry::from_provider_keys(&keys).unwrap();
        assert!(registry.has_provider("openai"));
        assert!(registry.has_provider("anthropic"));
        assert_eq!(
            registry.openai.as_ref().unwrap().base_url(),
            "http://openai.test"
        );
        assert_eq!(
            registry.anthropic.as_ref().unwrap().base_url(),
            "http://anthropic.test"
        );
        assert_eq!(
            registry.resolve_api_key("openai", None).unwrap().as_str(),
            "sk-o"
        );
        assert_eq!(
            registry
                .resolve_api_key("anthropic", Some("byok-key"))
                .unwrap()
                .as_str(),
            "byok-key"
        );
    }
}
