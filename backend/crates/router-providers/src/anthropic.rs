use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use reqwest::Client;
use router_translate::{AnthropicMessagesRequest, AnthropicUsage, OpenAiChatRequest};
use serde_json::Value;

use crate::client::ProviderClient;
use crate::error::ProviderError;
use crate::response::{ProviderResponse, TokenUsage};
use crate::stream::ProviderByteStream;

/// Default Anthropic API root (override with `ANTHROPIC_BASE_URL`).
pub const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";

/// Anthropic Messages API version header value.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// `reqwest` client for Anthropic Messages (`POST /v1/messages`).
#[derive(Debug, Clone)]
pub struct AnthropicClient {
    http: Client,
    base_url: String,
}

impl AnthropicClient {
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

    async fn post_messages(
        &self,
        request: &AnthropicMessagesRequest,
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        let mut body = request.clone();
        if body.max_tokens.is_none() {
            body.max_tokens = Some(4096);
        }
        if body.stream == Some(true) {
            body.stream = Some(false);
        }

        let url = format!("{}/v1/messages", self.base_url);
        let body_bytes = serde_json::to_vec(&body)
            .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        crate::prepared::validate_prepared_model_key(
            &body_bytes,
            "anthropic",
            body.model.as_deref().unwrap_or(""),
        )
        .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        let response = self
            .http
            .post(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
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
            return Err(ProviderError::from_status(
                status.as_u16(),
                body,
                retry_after,
            ));
        }

        let usage = extract_anthropic_usage(&bytes);
        Ok(ProviderResponse {
            status,
            headers,
            body: bytes,
            usage,
        })
    }

    /// `POST /v1/messages/count_tokens` against Anthropic (or a compatible base URL).
    pub async fn count_tokens(
        &self,
        body: &[u8],
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        let url = crate::passthrough::build_passthrough_url(
            &self.base_url,
            "/v1/messages/count_tokens",
            None,
            None,
        )?;
        let response = self
            .http
            .post(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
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
            return Err(ProviderError::from_status(
                status.as_u16(),
                body,
                retry_after,
            ));
        }

        Ok(ProviderResponse {
            status,
            headers,
            body: bytes,
            usage: None,
        })
    }

    /// Forward an Anthropic-compatible HTTP request to the configured base URL.
    ///
    /// Validates `path` / optional `raw_path` against passthrough safety rules
    /// (upstream `b276f80`) before issuing the upstream call.
    pub async fn passthrough(
        &self,
        method: http::Method,
        path: &str,
        raw_path: Option<&str>,
        query: Option<&str>,
        body: Option<&[u8]>,
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        let url = crate::passthrough::build_passthrough_url(&self.base_url, path, raw_path, query)?;
        let mut request = self
            .http
            .request(method, &url)
            .header("x-api-key", api_key)
            .header("anthropic-version", ANTHROPIC_VERSION);
        if let Some(bytes) = body.filter(|b| !b.is_empty()) {
            request = request
                .header("content-type", "application/json")
                .body(bytes.to_vec());
        }
        let response = request.send().await.map_err(map_reqwest_error)?;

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
            return Err(ProviderError::from_status(
                status.as_u16(),
                body,
                retry_after,
            ));
        }

        Ok(ProviderResponse {
            status,
            headers,
            body: bytes,
            usage: None,
        })
    }

    async fn post_messages_stream(
        &self,
        request: &AnthropicMessagesRequest,
        api_key: &str,
    ) -> Result<ProviderByteStream, ProviderError> {
        let mut body = request.clone();
        if body.max_tokens.is_none() {
            body.max_tokens = Some(4096);
        }
        body.stream = Some(true);

        let url = format!("{}/v1/messages", self.base_url);
        let body_bytes = serde_json::to_vec(&body)
            .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        crate::prepared::validate_prepared_model_key(
            &body_bytes,
            "anthropic",
            body.model.as_deref().unwrap_or(""),
        )
        .map_err(|err| ProviderError::InvalidResponse(err.to_string()))?;
        let response = self
            .http
            .post(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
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
            return Err(ProviderError::from_status(
                status.as_u16(),
                body,
                retry_after,
            ));
        }

        Ok(ProviderByteStream::from_response(response))
    }
}

#[async_trait]
impl ProviderClient for AnthropicClient {
    fn name(&self) -> &str {
        "anthropic"
    }

    async fn complete_chat(
        &self,
        _request: &OpenAiChatRequest,
        _api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        Err(ProviderError::Unsupported(
            "anthropic client does not accept OpenAI chat payloads directly; translate first"
                .into(),
        ))
    }

    async fn complete_messages(
        &self,
        request: &AnthropicMessagesRequest,
        api_key: &str,
    ) -> Result<ProviderResponse, ProviderError> {
        self.post_messages(request, api_key).await
    }

    async fn stream_chat(
        &self,
        _request: &OpenAiChatRequest,
        _api_key: &str,
    ) -> Result<ProviderByteStream, ProviderError> {
        Err(ProviderError::Unsupported(
            "anthropic client does not accept OpenAI chat payloads directly; translate first"
                .into(),
        ))
    }

    async fn stream_messages(
        &self,
        request: &AnthropicMessagesRequest,
        api_key: &str,
    ) -> Result<ProviderByteStream, ProviderError> {
        self.post_messages_stream(request, api_key).await
    }
}

fn extract_anthropic_usage(body: &Bytes) -> Option<TokenUsage> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let usage: AnthropicUsage = serde_json::from_value(value.get("usage")?.clone()).ok()?;
    Some(TokenUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        total_tokens: usage.input_tokens.saturating_add(usage.output_tokens),
    })
}

pub(crate) fn trim_trailing_slash(url: String) -> String {
    url.trim_end_matches('/').to_string()
}

pub(crate) fn map_reqwest_error(err: reqwest::Error) -> ProviderError {
    if err.is_timeout() {
        ProviderError::Timeout
    } else {
        ProviderError::Network(err.to_string())
    }
}

pub(crate) fn copy_headers(src: &reqwest::header::HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in src.iter() {
        if let Ok(name) = HeaderName::from_bytes(name.as_str().as_bytes()) {
            if let Ok(value) = HeaderValue::from_bytes(value.as_bytes()) {
                out.append(name, value);
            }
        }
    }
    out
}

pub(crate) fn parse_retry_after(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(http::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_translate::{AnthropicMessage, AnthropicMessageContent};
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn messages_success_extracts_usage() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .and(header("anthropic-version", ANTHROPIC_VERSION))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "model": "claude-haiku-4-5",
                "content": [{"type": "text", "text": "hi"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 3, "output_tokens": 2}
            })))
            .mount(&server)
            .await;

        let client = AnthropicClient::new(server.uri()).unwrap();
        let req = AnthropicMessagesRequest {
            model: Some("claude-haiku-4-5".into()),
            messages: vec![AnthropicMessage {
                role: "user".into(),
                content: AnthropicMessageContent::Text("hi".into()),
            }],
            max_tokens: Some(64),
            ..Default::default()
        };
        let resp = client
            .complete_messages(&req, "sk-ant-test")
            .await
            .expect("ok");
        assert_eq!(resp.status, StatusCode::OK);
        assert_eq!(
            resp.usage,
            Some(TokenUsage {
                input_tokens: 3,
                output_tokens: 2,
                total_tokens: 5
            })
        );
    }

    #[tokio::test]
    async fn stream_messages_yields_sse_bytes() {
        use futures_util::StreamExt;

        let server = MockServer::start().await;
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_s\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-haiku-4-5\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .mount(&server)
            .await;

        let client = AnthropicClient::new(server.uri()).unwrap();
        let req = AnthropicMessagesRequest {
            model: Some("claude-haiku-4-5".into()),
            messages: vec![AnthropicMessage {
                role: "user".into(),
                content: AnthropicMessageContent::Text("hi".into()),
            }],
            max_tokens: Some(16),
            stream: Some(true),
            ..Default::default()
        };
        let mut stream = client
            .stream_messages(&req, "sk-ant-test")
            .await
            .expect("ok");
        let mut buf = Vec::new();
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk.expect("bytes"));
        }
        let body = String::from_utf8(buf).unwrap();
        assert!(body.contains("message_start"));
        assert!(body.contains("message_stop"));
    }

    #[tokio::test]
    async fn passthrough_rejects_traversal_before_upstream() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let client = AnthropicClient::new(server.uri()).unwrap();
        let cases = [
            ("/v1/models/../../v1/messages/batches", None),
            ("/v1/models/..", None),
            ("/v1/models/a/b", Some("/v1/models/a%2Fb")),
            ("/v1/models/?limit=1000", None),
            ("/v1/models/claude#frag", None),
            (r"/v1/models/claude\sonnet", None),
        ];
        for (path, raw) in cases {
            let err = client
                .passthrough(http::Method::GET, path, raw, None, None, "sk-ant-test")
                .await
                .expect_err("rejected");
            assert!(
                matches!(err, ProviderError::InvalidResponse(_)),
                "path={path} err={err:?}"
            );
        }
    }

    #[tokio::test]
    async fn passthrough_preserves_encoded_base_prefix() {
        for prefix in ["/tenant%2F1", "/tenant%2F"] {
            let server = MockServer::start().await;
            let expected = format!("{prefix}/v1/models/claude-sonnet-4-6");
            Mock::given(method("GET"))
                .and(path(expected.as_str()))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": "claude-sonnet-4-6"
                })))
                .mount(&server)
                .await;

            let client = AnthropicClient::new(format!("{}{prefix}", server.uri())).unwrap();
            let resp = client
                .passthrough(
                    http::Method::GET,
                    "/v1/models/claude-sonnet-4-6",
                    None,
                    None,
                    None,
                    "sk-ant-test",
                )
                .await
                .expect("ok");
            assert_eq!(resp.status, StatusCode::OK);
        }
    }

    #[tokio::test]
    async fn messages_429_maps_to_rate_limited() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("retry-after", "7")
                    .set_body_string("slow down"),
            )
            .mount(&server)
            .await;

        let client = AnthropicClient::new(server.uri()).unwrap();
        let req = AnthropicMessagesRequest {
            model: Some("claude-haiku-4-5".into()),
            messages: vec![AnthropicMessage {
                role: "user".into(),
                content: AnthropicMessageContent::Text("hi".into()),
            }],
            max_tokens: Some(16),
            ..Default::default()
        };
        let err = client
            .complete_messages(&req, "sk-ant-test")
            .await
            .expect_err("429");
        match err {
            ProviderError::RateLimited { retry_after, body } => {
                assert_eq!(retry_after, Some(7));
                assert_eq!(body, "slow down");
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
