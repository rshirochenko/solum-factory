//! Upstream provider HTTP clients (Anthropic + OpenAI) and registry.

pub mod anthropic;
pub mod client;
pub mod codex_reject;
pub mod error;
pub mod openai;
pub mod passthrough;
pub mod prepared;
pub mod registry;
pub mod response;
pub mod stream;

pub use anthropic::{AnthropicClient, ANTHROPIC_VERSION, DEFAULT_ANTHROPIC_BASE_URL};
pub use client::ProviderClient;
pub use codex_reject::{
    codex_oauth_credential_rejected, is_codex_quota_error_type, CODEX_QUOTA_ERROR_TYPES,
};
pub use error::ProviderError;
pub use openai::{OpenAiClient, DEFAULT_OPENAI_BASE_URL};
pub use passthrough::{
    build_passthrough_url, is_gateway_provider, is_valid_model_path_segment,
    validate_passthrough_path, PROVIDER_ANTHROPIC, PROVIDER_ANTHROPIC_GATEWAY,
    PROVIDER_OPENAI_GATEWAY,
};
pub use prepared::{validate_prepared_model_key, TargetMismatchError};
pub use registry::{ProviderFormat, ProviderRegistry};
pub use response::{ProviderResponse, TokenUsage};
pub use stream::ProviderByteStream;
