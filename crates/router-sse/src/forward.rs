//! Pass-through SSE forwarder with usage / TTFT observation.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream::Stream;
use futures_util::StreamExt;
use serde_json::Value;
use tokio::time::timeout;

use crate::error::SseError;
use crate::parse::{encode_comment, encode_frame, SseFrame, SseParser};

/// Token usage extracted from streaming SSE payloads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Observability side-channel collected while forwarding SSE bytes.
#[derive(Debug, Clone, Default)]
pub struct StreamTelemetry {
    /// Time from forwarder creation to first non-empty byte.
    pub ttft: Option<Duration>,
    /// Last observed usage from OpenAI or Anthropic frames.
    pub usage: Option<StreamUsage>,
    /// True once a terminal frame (`[DONE]` or `message_stop`) was seen.
    pub terminal_seen: bool,
    /// True once any framed SSE event with payload was seen.
    pub framed: bool,
}

/// Byte/frame pass-through that preserves `text/event-stream` framing while
/// extracting usage and TTFT for telemetry.
#[derive(Debug)]
pub struct PassthroughForwarder {
    parser: SseParser,
    started: Instant,
    telemetry: StreamTelemetry,
}

impl Default for PassthroughForwarder {
    fn default() -> Self {
        Self::new()
    }
}

impl PassthroughForwarder {
    /// Create a forwarder; TTFT clock starts immediately.
    pub fn new() -> Self {
        Self {
            parser: SseParser::new(),
            started: Instant::now(),
            telemetry: StreamTelemetry::default(),
        }
    }

    /// Observe upstream bytes and return the same bytes for client relay.
    pub fn observe(&mut self, chunk: Bytes) -> Result<Bytes, SseError> {
        if self.telemetry.ttft.is_none() && !chunk.is_empty() {
            self.telemetry.ttft = Some(self.started.elapsed());
        }
        let frames = self.parser.push(&chunk)?;
        for frame in frames {
            self.note_frame(&frame);
        }
        Ok(chunk)
    }

    /// Flush a complete trailing frame at clean EOF.
    pub fn finish(&mut self) -> Result<Option<Bytes>, SseError> {
        if let Some(frame) = self.parser.finish()? {
            self.note_frame(&frame);
            return Ok(Some(encode_observed_frame(&frame)));
        }
        Ok(None)
    }

    /// Borrow collected telemetry.
    pub fn telemetry(&self) -> &StreamTelemetry {
        &self.telemetry
    }

    /// Take telemetry by value.
    pub fn into_telemetry(self) -> StreamTelemetry {
        self.telemetry
    }

    fn note_frame(&mut self, frame: &SseFrame) {
        self.telemetry.framed = self.telemetry.framed
            || frame.event.is_some()
            || !frame.data.is_empty()
            || frame.is_comment_only();
        if frame.is_done()
            || frame.event.as_deref() == Some("message_stop")
            || frame.data.contains("\"type\":\"message_stop\"")
        {
            self.telemetry.terminal_seen = true;
        }
        if let Some(usage) = extract_usage_from_frame(frame) {
            self.telemetry.usage = Some(usage);
        }
    }
}

fn encode_observed_frame(frame: &SseFrame) -> Bytes {
    if frame.is_comment_only() {
        let comment = frame.comments.first().map(String::as_str).unwrap_or("");
        return encode_comment(comment);
    }
    encode_frame(frame.event.as_deref(), &frame.data)
}

fn extract_usage_from_frame(frame: &SseFrame) -> Option<StreamUsage> {
    if frame.data.trim().is_empty() || frame.is_done() {
        return None;
    }
    let value: Value = serde_json::from_str(frame.data.trim()).ok()?;
    if let Some(usage) = value.get("usage") {
        if let Some(input) = usage.get("prompt_tokens").and_then(Value::as_u64) {
            let output = usage
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            return Some(StreamUsage {
                input_tokens: input,
                output_tokens: output,
            });
        }
        let input = usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if input > 0 || output > 0 {
            return Some(StreamUsage {
                input_tokens: input,
                output_tokens: output,
            });
        }
    }
    if let Some(usage) = value.get("message").and_then(|m| m.get("usage")) {
        let input = usage
            .get("input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = usage
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if input > 0 || output > 0 {
            return Some(StreamUsage {
                input_tokens: input,
                output_tokens: output,
            });
        }
    }
    None
}

/// Default SSE idle timeout (parity with upstream `ROUTER_SSE_IDLE_TIMEOUT_SECONDS`).
pub const DEFAULT_SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

/// Await the next stream item with an idle timeout.
pub async fn next_with_idle<S, T>(stream: &mut S, idle: Duration) -> Result<Option<T>, SseError>
where
    S: Stream<Item = T> + Unpin,
{
    match timeout(idle, stream.next()).await {
        Ok(item) => Ok(item),
        Err(_) => Err(SseError::IdleTimeout(idle)),
    }
}

/// Apply idle timeout to each poll of an upstream byte stream.
pub fn with_idle_timeout<S, E>(
    inner: S,
    idle: Duration,
) -> impl Stream<Item = Result<Bytes, SseError>>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin + Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    futures_util::stream::unfold(Some(inner), move |state| async move {
        let mut inner = state?;
        match timeout(idle, inner.next()).await {
            Ok(Some(Ok(bytes))) => Some((Ok(bytes), Some(inner))),
            // Drop upstream on error / idle so the connection is cancelled.
            Ok(Some(Err(err))) => Some((Err(SseError::Failed(err.to_string())), None)),
            Ok(None) => None,
            Err(_) => Some((Err(SseError::IdleTimeout(idle)), None)),
        }
    })
}

/// Wrap an upstream byte stream with idle-timeout + pass-through observation.
///
/// Terminates after the first upstream / parse error (no infinite error spam).
/// When the returned stream is dropped (client disconnect), the upstream
/// `inner` stream is dropped too — no leaked tasks, no panic.
pub fn passthrough_with_idle<S, E>(
    inner: S,
    idle: Duration,
) -> impl Stream<Item = Result<Bytes, SseError>>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin + Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let forwarder = Arc::new(Mutex::new(PassthroughForwarder::new()));
    let push_f = Arc::clone(&forwarder);
    let finish_f = Arc::clone(&forwarder);
    map_upstream_stream(
        inner,
        idle,
        move |chunk| {
            let observed = push_f
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .observe(Bytes::copy_from_slice(chunk))?;
            Ok(vec![observed])
        },
        move || {
            Ok(finish_f
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .finish()?
                .into_iter()
                .collect::<Vec<_>>())
        },
    )
}

/// Map an upstream byte stream through push/finish callbacks with idle timeout.
///
/// On clean EOF, `finish` runs once. Dropping the returned stream drops `inner`
/// (client disconnect cancels upstream; no leaked tasks).
pub fn map_upstream_stream<S, E, P, F>(
    inner: S,
    idle: Duration,
    push: P,
    finish: F,
) -> impl Stream<Item = Result<Bytes, SseError>>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin + Send + 'static,
    E: std::fmt::Display + Send + 'static,
    P: FnMut(&[u8]) -> Result<Vec<Bytes>, SseError> + Send + 'static,
    F: FnMut() -> Result<Vec<Bytes>, SseError> + Send + 'static,
{
    let timed: Pin<Box<dyn Stream<Item = Result<Bytes, SseError>> + Send>> =
        Box::pin(with_idle_timeout(inner, idle));
    futures_util::stream::unfold(
        MapState {
            upstream: timed,
            push: Some(push),
            finish: Some(finish),
            pending: VecDeque::new(),
            eof: false,
        },
        |mut state| async move {
            loop {
                if let Some(bytes) = state.pending.pop_front() {
                    return Some((Ok(bytes), state));
                }
                if state.eof {
                    return None;
                }
                match state.upstream.next().await {
                    Some(Ok(chunk)) => {
                        let push = state.push.as_mut()?;
                        match push(&chunk) {
                            Ok(frames) => {
                                for frame in frames {
                                    if !frame.is_empty() {
                                        state.pending.push_back(frame);
                                    }
                                }
                            }
                            Err(err) => {
                                state.eof = true;
                                state.push = None;
                                state.finish = None;
                                return Some((Err(err), state));
                            }
                        }
                    }
                    Some(Err(err)) => {
                        state.eof = true;
                        state.push = None;
                        state.finish = None;
                        return Some((Err(err), state));
                    }
                    None => {
                        state.eof = true;
                        if let Some(mut finish) = state.finish.take() {
                            state.push = None;
                            match finish() {
                                Ok(frames) => {
                                    for frame in frames {
                                        if !frame.is_empty() {
                                            state.pending.push_back(frame);
                                        }
                                    }
                                }
                                Err(err) => return Some((Err(err), state)),
                            }
                        }
                    }
                }
            }
        },
    )
}

struct MapState<P, F> {
    upstream: Pin<Box<dyn Stream<Item = Result<Bytes, SseError>> + Send>>,
    push: Option<P>,
    finish: Option<F>,
    pending: VecDeque<Bytes>,
    eof: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll};

    use futures_util::stream;

    #[test]
    fn extracts_openai_usage_and_ttft() {
        let mut f = PassthroughForwarder::new();
        let chunk = Bytes::from_static(
            b"data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"x\"},\"finish_reason\":null}],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2,\"total_tokens\":11}}\n\n",
        );
        let out = f.observe(chunk.clone()).unwrap();
        assert_eq!(out, chunk);
        assert!(f.telemetry().ttft.is_some());
        assert_eq!(
            f.telemetry().usage,
            Some(StreamUsage {
                input_tokens: 9,
                output_tokens: 2
            })
        );
    }

    #[test]
    fn extracts_anthropic_usage_and_terminal() {
        let mut f = PassthroughForwarder::new();
        let _ = f
            .observe(Bytes::from_static(
                b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":4,\"output_tokens\":5}}\n\n",
            ))
            .unwrap();
        let _ = f
            .observe(Bytes::from_static(
                b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
            ))
            .unwrap();
        assert!(f.telemetry().terminal_seen);
        assert_eq!(
            f.telemetry().usage,
            Some(StreamUsage {
                input_tokens: 4,
                output_tokens: 5
            })
        );
    }

    #[tokio::test]
    async fn drop_mid_stream_does_not_panic() {
        let upstream = stream::iter(vec![
            Ok::<Bytes, String>(Bytes::from_static(b"data: {\"a\":1}\n\n")),
            Ok(Bytes::from_static(b"data: [DONE]\n\n")),
        ]);
        let mut s = Box::pin(passthrough_with_idle(upstream, Duration::from_secs(5)));
        let first = s.next().await.unwrap().unwrap();
        assert!(!first.is_empty());
        drop(s); // client disconnect
    }

    /// Upstream stream that records Drop — proves client disconnect cancels upstream.
    struct DropTrackStream {
        items: VecDeque<Result<Bytes, String>>,
        dropped: Arc<AtomicBool>,
    }

    impl Stream for DropTrackStream {
        type Item = Result<Bytes, String>;

        fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.items.pop_front())
        }
    }

    impl Drop for DropTrackStream {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn client_disconnect_cancels_upstream() {
        let dropped = Arc::new(AtomicBool::new(false));
        let upstream = DropTrackStream {
            items: VecDeque::from([
                Ok(Bytes::from_static(b"data: {\"a\":1}\n\n")),
                Ok(Bytes::from_static(b"data: more\n\n")),
                Ok(Bytes::from_static(b"data: [DONE]\n\n")),
            ]),
            dropped: Arc::clone(&dropped),
        };
        let mut s = Box::pin(passthrough_with_idle(upstream, Duration::from_secs(5)));
        let first = s.next().await.unwrap().unwrap();
        assert!(!first.is_empty());
        assert!(
            !dropped.load(Ordering::SeqCst),
            "upstream must stay alive while client reads"
        );
        drop(s); // client disconnect mid-stream
        assert!(
            dropped.load(Ordering::SeqCst),
            "upstream must be dropped when client disconnects"
        );
    }

    #[tokio::test]
    async fn passthrough_terminates_after_upstream_error() {
        let upstream = stream::iter(vec![
            Ok::<Bytes, String>(Bytes::from_static(b"data: ok\n\n")),
            Err("boom".into()),
            Ok(Bytes::from_static(b"data: should-not-appear\n\n")),
        ]);
        let mut s = Box::pin(passthrough_with_idle(upstream, Duration::from_secs(5)));
        let first = s.next().await.unwrap().unwrap();
        assert!(String::from_utf8_lossy(&first).contains("ok"));
        let err = s.next().await.unwrap().unwrap_err();
        assert!(err.to_string().contains("boom"));
        assert!(s.next().await.is_none(), "stream must end after error");
    }
}
