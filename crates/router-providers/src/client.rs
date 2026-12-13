use async_trait::async_trait;
use router_translate::{AnthropicMessagesRequest, OpenAiChatRequest};

use crate::error::ProviderError;
use crate::response::ProviderResponse;

/// Async port for non-streaming upstream LLM completions.
#[async_trait]
pub trait ProviderClient: Send + Sync {
    /// Provider name (`anthropic`, `openai`, …).
    fn name(&self) -> &str;

    /// OpenAI Chat Completions non-streaming call.
    async fn complete_chat(
        &self,
        request: &OpenAiChatRequest,
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError>;

    /// Anthropic Messages non-streaming call.
    async fn complete_messages(
        &self,
        request: &AnthropicMessagesRequest,
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError>;
}
