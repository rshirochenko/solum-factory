//! Streaming provider response types.

use std::pin::Pin;

use bytes::Bytes;
use futures_util::stream::{Stream, StreamExt};
use http::{HeaderMap, StatusCode};

use crate::error::ProviderError;

/// Streaming upstream response: headers/status already validated as success.
///
/// Dropping the stream cancels the underlying HTTP body (client disconnect
/// safety). No background tasks are spawned.
pub struct ProviderByteStream {
    pub status: StatusCode,
    pub headers: HeaderMap,
    inner: Pin<Box<dyn Stream<Item = Result<Bytes, ProviderError>> + Send>>,
}

impl ProviderByteStream {
    /// Build from a successful `reqwest::Response` (status already checked).
    pub fn from_response(response: reqwest::Response) -> Self {
        let status =
            StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let headers = crate::anthropic::copy_headers(response.headers());
        let inner = response.bytes_stream().map(|item| {
            item.map_err(|err| {
                if err.is_timeout() {
                    ProviderError::Timeout
                } else {
                    ProviderError::Network(err.to_string())
                }
            })
        });
        Self {
            status,
            headers,
            inner: Box::pin(inner),
        }
    }

    /// Test / DI helper: wrap an arbitrary byte stream.
    pub fn from_stream<S>(status: StatusCode, headers: HeaderMap, stream: S) -> Self
    where
        S: Stream<Item = Result<Bytes, ProviderError>> + Send + 'static,
    {
        Self {
            status,
            headers,
            inner: Box::pin(stream),
        }
    }

    /// Consume into the raw byte stream.
    pub fn into_stream(self) -> Pin<Box<dyn Stream<Item = Result<Bytes, ProviderError>> + Send>> {
        self.inner
    }
}

impl Stream for ProviderByteStream {
    type Item = Result<Bytes, ProviderError>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}
