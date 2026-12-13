//! Upstream provider HTTP clients (Anthropic + OpenAI) and registry.

pub mod anthropic;
pub mod client;
pub mod error;
pub mod openai;
pub mod registry;
pub mod response;
pub mod stream;

pub use anthropic::{AnthropicClient, ANTHROPIC_VERSION, DEFAULT_ANTHROPIC_BASE_URL};
pub use client::ProviderClient;
pub use error::ProviderError;
pub use openai::{OpenAiClient, DEFAULT_OPENAI_BASE_URL};
pub use registry::{ProviderFormat, ProviderRegistry};
pub use response::{ProviderResponse, TokenUsage};
pub use stream::ProviderByteStream;
