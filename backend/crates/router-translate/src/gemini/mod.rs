//! Gemini generateContent shapes and OpenAI translation helpers.
//!
//! Pure-Rust port of the Solum-relevant subset of upstream
//! `internal/translate` Gemini support, including weave-os/router@d634538
//! (preserve `functionResponse` under `role=model`).

pub mod conversation;
pub mod features;
pub mod parts;
pub mod to_openai;

pub use conversation::{
    escalation_gemini_message_role, gemini_conversation_messages,
    gemini_escalation_role_for_content, ConversationMessage, ConversationToolCall,
    ConversationToolResult, EscalationRole,
};
pub use features::{
    classify_last_message_gemini, gemini_ends_with_user_prompt, gemini_last_kind,
    gemini_last_user_message, gemini_routing_prompt_facts, GeminiLastKind,
    GeminiLastUserMessageInfo, GeminiRoutingPromptFacts,
};
pub use parts::{
    gemini_call_part, gemini_part_field, gemini_parts_have_spoken_text,
    gemini_parts_have_tool_call, gemini_parts_have_tool_result, gemini_parts_text,
    gemini_parts_text_without_thoughts, gemini_response_part, gemini_tool_result_turn,
};
pub use to_openai::{
    gemini_system_text, gemini_to_openai_chat, gemini_to_openai_chat_body,
    ERR_GEMINI_CACHED_CONTENT,
};
