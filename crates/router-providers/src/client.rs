use async_trait::async_trait;
use router_translate::{AnthropicMessagesRequest, OpenAiChatRequest};

use crate::error::ProviderError;
use crate::response::ProviderResponse;
use crate::stream::ProviderByteStream;

/// Async port for upstream LLM completions (non-stream + stream).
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

    /// OpenAI Chat Completions streaming call (`stream: true`).
    async fn stream_chat(
        &self,
        request: &OpenAiChatRequest,
        api_key: &str,
    ) -> Result<ProviderByteStream, ProviderError>;

    /// Anthropic Messages streaming call (`stream: true`).
    async fn stream_messages(
        &self,
        request: &AnthropicMessagesRequest,
        api_key: &str,
    ) -> Result<ProviderByteStream, ProviderError>;
}
