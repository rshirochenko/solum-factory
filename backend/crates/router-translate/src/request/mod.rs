//! Request translation between Anthropic Messages and OpenAI Chat Completions.

mod anthropic_to_openai;
mod openai_to_anthropic;

pub use anthropic_to_openai::{anthropic_to_openai_request, AnthropicToOpenAiOptions};
pub use openai_to_anthropic::{openai_to_anthropic_request, OpenAiToAnthropicOptions};
