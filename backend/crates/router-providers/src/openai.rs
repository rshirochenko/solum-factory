use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use http::StatusCode;
use reqwest::Client;
use router_translate::{AnthropicMessagesRequest, OpenAiChatRequest, OpenAiUsage};
use serde_json::Value;

use crate::anthropic::{copy_headers, map_reqwest_error, parse_retry_after, trim_trailing_slash};
use crate::client::ProviderClient;
use crate::error::ProviderError;
use crate::response::{ProviderResponse, TokenUsage};
use crate::stream::ProviderByteStream;

/// Default OpenAI API root (override with `OPENAI_BASE_URL`).
pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// `reqwest` client for OpenAI Chat Completions (`POST /v1/chat/completions`).
#[derive(Debug, Clone)]
pub struct OpenAiClient {
    http: Client,
    base_url: String,
}

impl OpenAiClient {
    /// Build a client with the given base URL (no trailing slash).
    pub fn new(base_url: impl Into<String>) -> Result<Self, ProviderError> {
        let http = Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
            .build()
            .map_err(|err| ProviderError::Network(err.to_string()))?;
        Ok(Self {
            http,
            base_url: trim_trailing_slash(base_url.into()),
        })
    }

    /// Base URL used for upstream calls (useful in tests).
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Native OpenAI Responses (`POST /v1/responses`) with a raw JSON body.
    ///
    /// Used when `previous_response_id` forces native-only serving (#3117).
    pub async fn complete_responses_raw(
        &self,
        body: &[u8],
        model: &str,
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        crate::prepared::validate_prepared_model_key(body, "openai", model)
            .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        let url = format!("{}/v1/responses", self.base_url);
        let response = self
            .http
            .post(&url)
            .header("authorization", format!("Bearer {api_key}"))
            .header("content-type", "application/json")
            .body(body.to_vec())
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let status =
            StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let headers = copy_headers(response.headers());
        let retry_after = parse_retry_after(&headers);
        let bytes = response
            .bytes()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;

        if !status.is_success() {
            let body = String::from_utf8_lossy(&bytes).into_owned();
            return Err(ProviderError::from_openai_status(
                status.as_u16(),
                body,
                retry_after,
            ));
        }

        let usage = extract_openai_usage(&bytes).or_else(|| extract_responses_usage(&bytes));
        Ok(ProviderResponse {
            status,
            headers,
            body: bytes,
            usage,
        })
    }

    async fn post_chat(
        &self,
        request: &OpenAiChatRequest,
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        let mut body = request.clone();
        if body.stream == Some(true) {
            body.stream = Some(false);
        }

        let url = format!("{}/v1/chat/completions", self.base_url);
        let body_bytes = serde_json::to_vec(&body)
            .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        crate::prepared::validate_prepared_model_key(
            &body_bytes,
            "openai",
            body.model.as_deref().unwrap_or(""),
        )
        .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        let response = self
            .http
            .post(&url)
            .header("authorization", format!("Bearer {api_key}"))
            .header("content-type", "application/json")
            .body(body_bytes)
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let status =
            StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let headers = copy_headers(response.headers());
        let retry_after = parse_retry_after(&headers);
        let bytes = response
            .bytes()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;

        if !status.is_success() {
            let body = String::from_utf8_lossy(&bytes).into_owned();
            return Err(ProviderError::from_openai_status(
                status.as_u16(),
                body,
                retry_after,
            ));
        }

        let usage = extract_openai_usage(&bytes);
        Ok(ProviderResponse {
            status,
            headers,
            body: bytes,
            usage,
        })
    }

    async fn post_chat_stream(
        &self,
        request: &OpenAiChatRequest,
        api_key: &str,
    ) -> Result<ProviderByteStream, ProviderError> {
        let mut body = request.clone();
        body.stream = Some(true);

        let url = format!("{}/v1/chat/completions", self.base_url);
        let body_bytes = serde_json::to_vec(&body)
            .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        crate::prepared::validate_prepared_model_key(
            &body_bytes,
            "openai",
            body.model.as_deref().unwrap_or(""),
        )
        .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        let response = self
            .http
            .post(&url)
            .header("authorization", format!("Bearer {api_key}"))
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .body(body_bytes)
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let status =
            StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        if !status.is_success() {
            let headers = copy_headers(response.headers());
            let retry_after = parse_retry_after(&headers);
            let bytes = response
                .bytes()
                .await
                .map_err(|err| ProviderError::Network(err.to_string()))?;
            let body = String::from_utf8_lossy(&bytes).into_owned();
            return Err(ProviderError::from_openai_status(
                status.as_u16(),
                body,
                retry_after,
            ));
        }

        Ok(ProviderByteStream::from_response(response))
    }
}

#[async_trait]
impl ProviderClient for OpenAiClient {
    fn name(&self) -> &str {
        "openai"
    }

    async fn complete_chat(
        &self,
        request: &OpenAiChatRequest,
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        self.post_chat(request, api_key).await
    }

    async fn complete_messages(
        &self,
        _request: &AnthropicMessagesRequest,
        _api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        Err(ProviderError::Unsupported(
            "openai client does not accept Anthropic messages payloads directly; translate first"
                .into(),
        ))
    }

    async fn stream_chat(
        &self,
        request: &OpenAiChatRequest,
        api_key: &str,
    ) -> Result<ProviderByteStream, ProviderError> {
        self.post_chat_stream(request, api_key).await
    }

    async fn stream_messages(
        &self,
        _request: &AnthropicMessagesRequest,
        _api_key: &str,
    ) -> Result<ProviderByteStream, ProviderError> {
        Err(ProviderError::Unsupported(
            "openai client does not accept Anthropic messages payloads directly; translate first"
                .into(),
        ))
    }
}

fn extract_openai_usage(body: &Bytes) -> Option<TokenUsage> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let usage: OpenAiUsage = serde_json::from_value(value.get("usage")?.clone()).ok()?;
    Some(TokenUsage {
        input_tokens: usage.prompt_tokens,
        output_tokens: usage.completion_tokens,
        total_tokens: if usage.total_tokens > 0 {
            usage.total_tokens
        } else {
            usage.prompt_tokens.saturating_add(usage.completion_tokens)
        },
    })
}

fn extract_responses_usage(body: &Bytes) -> Option<TokenUsage> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let usage = value.get("usage")?;
    let input = usage
        .get("input_tokens")
        .or_else(|| usage.get("prompt_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = usage
        .get("output_tokens")
        .or_else(|| usage.get("completion_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total = usage
        .get("total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| input.saturating_add(output));
    if input == 0 && output == 0 && total == 0 {
        return None;
    }
    Some(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_translate::{OpenAiChatMessage, OpenAiMessageContent};
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn chat_success_extracts_usage() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer sk-test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "chatcmpl_1",
                "object": "chat.completion",
                "model": "gpt-4.1-mini",
                "choices": [{
                    "index": 0,
                    "message": {"role": "assistant", "content": "hi"},
                    "finish_reason": "stop"
                }],
                "usage": {
                    "prompt_tokens": 4,
                    "completion_tokens": 1,
                    "total_tokens": 5
                }
            })))
            .mount(&server)
            .await;

        let client = OpenAiClient::new(server.uri()).unwrap();
        let req = OpenAiChatRequest {
            model: Some("gpt-4.1-mini".into()),
            messages: vec![OpenAiChatMessage {
                role: "user".into(),
                content: Some(OpenAiMessageContent::Text("hi".into())),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            }],
            ..Default::default()
        };
        let resp = client.complete_chat(&req, "sk-test").await.expect("ok");
        assert_eq!(resp.status, StatusCode::OK);
        assert_eq!(
            resp.usage,
            Some(TokenUsage {
                input_tokens: 4,
                output_tokens: 1,
                total_tokens: 5
            })
        );
    }

    #[tokio::test]
    async fn stream_chat_yields_sse_bytes() {
        use futures_util::StreamExt;

        let server = MockServer::start().await;
        let sse = concat!(
            "data: {\"id\":\"chatcmpl_s\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"gpt-4.1-mini\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"},\"finish_reason\":null}]}\n\n",
            "data: [DONE]\n\n",
        );
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let client = OpenAiClient::new(server.uri()).unwrap();
        let req = OpenAiChatRequest {
            model: Some("gpt-4.1-mini".into()),
            messages: vec![OpenAiChatMessage {
                role: "user".into(),
                content: Some(OpenAiMessageContent::Text("hi".into())),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            }],
            stream: Some(true),
            ..Default::default()
        };
        let mut stream = client.stream_chat(&req, "sk-test").await.expect("ok");
        let mut buf = Vec::new();
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk.expect("bytes"));
        }
        let body = String::from_utf8(buf).unwrap();
        assert!(body.contains("chat.completion.chunk"));
        assert!(body.contains("data: [DONE]"));
    }

    #[tokio::test]
    async fn chat_401_maps_to_auth() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
            .mount(&server)
            .await;

        let client = OpenAiClient::new(server.uri()).unwrap();
        let req = OpenAiChatRequest {
            model: Some("gpt-4.1-mini".into()),
            messages: vec![OpenAiChatMessage {
                role: "user".into(),
                content: Some(OpenAiMessageContent::Text("hi".into())),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            }],
            ..Default::default()
        };
        let err = client.complete_chat(&req, "sk-bad").await.expect_err("401");
        match err {
            ProviderError::Auth { status, body } => {
                assert_eq!(status, 401);
                assert_eq!(body, "bad key");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    fn sample_chat_request() -> OpenAiChatRequest {
        OpenAiChatRequest {
            model: Some("gpt-4.1-mini".into()),
            messages: vec![OpenAiChatMessage {
                role: "user".into(),
                content: Some(OpenAiMessageContent::Text("hi".into())),
                tool_calls: None,
                tool_call_id: None,
                name: None,
                reasoning_content: None,
            }],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn chat_403_policy_maps_to_request_failed() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(403).set_body_string(
                r#"{"error":{"type":"invalid_request_error","message":"model not allowed for this account"}}"#,
            ))
            .mount(&server)
            .await;

        let client = OpenAiClient::new(server.uri()).unwrap();
        let err = client
            .complete_chat(&sample_chat_request(), "sk-test")
            .await
            .expect_err("403 policy");
        match err {
            ProviderError::RequestFailed { status, body } => {
                assert_eq!(status, 403);
                assert!(body.contains("invalid_request_error"));
            }
            other => panic!("policy 403 must not be Auth, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn chat_403_permission_maps_to_auth() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(403).set_body_string(
                r#"{"error":{"type":"permission_error","message":"OAuth not allowed"}}"#,
            ))
            .mount(&server)
            .await;

        let client = OpenAiClient::new(server.uri()).unwrap();
        let err = client
            .complete_chat(&sample_chat_request(), "sk-test")
            .await
            .expect_err("403 permission");
        match err {
            ProviderError::Auth { status, body } => {
                assert_eq!(status, 403);
                assert!(body.contains("permission_error"));
            }
            other => panic!("permission 403 must stay Auth, got {other:?}"),
        }
    }
}
