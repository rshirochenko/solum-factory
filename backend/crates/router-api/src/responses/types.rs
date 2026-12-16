//! OpenAI Responses API wire types (MVP subset).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// OpenAI Responses request (MVP subset).
#[derive(Debug, Clone, Deserialize)]
pub struct ResponsesRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub input: ResponsesInput,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub tools: Option<Vec<Value>>,
    #[serde(default)]
    pub metadata: Option<Value>,
    /// Continue a stored OpenAI Responses turn (native-only when non-empty).
    #[serde(default)]
    pub previous_response_id: Option<String>,
    /// Optional strategy override (also accepted via `x-router-strategy`).
    #[serde(default)]
    pub strategy: Option<String>,
    /// Optional dedicated rescue model id (Issue 14 sibling rescue).
    #[serde(default)]
    pub rescue_model: Option<String>,
}

/// `input` may be a plain string or a list of message-like items.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ResponsesInput {
    Text(String),
    Items(Vec<Value>),
}

/// OpenAI Responses-shaped success body (MVP).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponsesResponse {
    pub id: String,
    pub object: String,
    pub status: String,
    pub model: String,
    pub output: Vec<ResponsesOutputItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incomplete_details: Option<ResponsesIncompleteDetails>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<ResponsesUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// Details when `status` is `"incomplete"` (e.g. max output tokens).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResponsesIncompleteDetails {
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponsesOutputItem {
    #[serde(rename = "type")]
    pub item_type: String,
    pub id: String,
    pub role: String,
    pub content: Vec<ResponsesContentPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponsesContentPart {
    #[serde(rename = "type")]
    pub part_type: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ResponsesUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
}
