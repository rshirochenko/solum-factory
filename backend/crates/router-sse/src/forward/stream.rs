//! Idle-timeout and passthrough stream combinators.

use std::collections::VecDeque;
use std::pin::Pin;
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::Stream;
use futures_util::StreamExt;
use tokio::time::timeout;

use crate::error::SseError;

use super::forwarder::{PassthroughForwarder, StreamEndReason, StreamTelemetry};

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
            Ok(Some(Err(err))) => Some((Err(SseError::Failed(err.to_string())), Some(inner))),
            Ok(None) => None,
            Err(_) => Some((Err(SseError::IdleTimeout(idle)), None)),
        }
    })
}

/// Wrap an upstream byte stream with idle-timeout + pass-through observation.
///
/// When the returned stream is dropped (client disconnect), the upstream
/// `inner` stream is dropped too — no leaked tasks, no panic.
///
/// Does **not** invoke a persist callback; prefer [`passthrough_with_persist`]
/// when usage must be recorded (issue #42).
pub fn passthrough_with_idle<S, E>(
    inner: S,
    idle: Duration,
) -> impl Stream<Item = Result<Bytes, SseError>>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin + Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let mut forwarder = PassthroughForwarder::new();
    with_idle_timeout(inner, idle).map(move |item| match item {
        Ok(bytes) => forwarder.observe(bytes),
        Err(err) => Err(err),
    })
}

/// Pass-through observation with idle timeout and a single end-of-stream callback.
///
/// `on_end` runs exactly once for clean EOF, idle timeout, or client disconnect
/// (Drop). The third argument is the modeled record count (0 or 1); persist when
/// it is `1` (`MustPersistFramed` / issue #42).
pub fn passthrough_with_persist<S, E, F>(
    inner: S,
    idle: Duration,
    on_end: F,
) -> impl Stream<Item = Result<Bytes, SseError>>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin + Send + 'static,
    E: std::fmt::Display + Send + 'static,
    F: FnOnce(StreamEndReason, StreamTelemetry, u64) + Send + 'static,
{
    let timed: Pin<Box<dyn Stream<Item = Result<Bytes, SseError>> + Send>> =
        Box::pin(with_idle_timeout(inner, idle));
    futures_util::stream::unfold(
        PersistPassthroughState {
            upstream: Some(timed),
            forwarder: PassthroughForwarder::new(),
            on_end: Some(Box::new(on_end)),
            pending: VecDeque::new(),
            done: false,
        },
        |mut state| async move {
            if state.done {
                return None;
            }
            if let Some(bytes) = state.pending.pop_front() {
                return Some((Ok(bytes), state));
            }
            let upstream = state.upstream.as_mut()?;
            match upstream.next().await {
                Some(Ok(chunk)) => match state.forwarder.observe(chunk) {
                    Ok(bytes) => Some((Ok(bytes), state)),
                    Err(err) => {
                        state.finalize(StreamEndReason::Eof);
                        state.upstream = None;
                        Some((Err(err), state))
                    }
                },
                Some(Err(err)) => {
                    let reason = if matches!(err, SseError::IdleTimeout(_)) {
                        StreamEndReason::Idle
                    } else {
                        StreamEndReason::Eof
                    };
                    state.finalize(reason);
                    state.upstream = None;
                    Some((Err(err), state))
                }
                None => {
                    match state.forwarder.finish() {
                        Ok(Some(trailing)) => state.pending.push_back(trailing),
                        Ok(None) => {}
                        Err(err) => {
                            // `finish()` always marks end (even on flush Err).
                            state.take_on_end(StreamEndReason::Eof);
                            state.upstream = None;
                            return Some((Err(err), state));
                        }
                    }
                    // `finish()` already marked end; fire persist callback once.
                    state.take_on_end(StreamEndReason::Eof);
                    state.upstream = None;
                    state.done = true;
                    state.pending.pop_front().map(|bytes| (Ok(bytes), state))
                }
            }
        },
    )
}

type PersistOnEnd = Box<dyn FnOnce(StreamEndReason, StreamTelemetry, u64) + Send>;
type TimedByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, SseError>> + Send>>;

struct PersistPassthroughState {
    upstream: Option<TimedByteStream>,
    forwarder: PassthroughForwarder,
    on_end: Option<PersistOnEnd>,
    pending: VecDeque<Bytes>,
    done: bool,
}

impl PersistPassthroughState {
    fn finalize(&mut self, reason: StreamEndReason) {
        match reason {
            StreamEndReason::Eof => {
                let _ = self.forwarder.finish();
            }
            StreamEndReason::Disconnect => self.forwarder.note_disconnect(),
            StreamEndReason::Idle => self.forwarder.note_idle(),
        }
        self.take_on_end(reason);
    }

    fn take_on_end(&mut self, reason: StreamEndReason) {
        if let Some(on_end) = self.on_end.take() {
            let records = self.forwarder.records();
            let telemetry = self.forwarder.telemetry().clone();
            on_end(reason, telemetry, records);
        }
    }
}

impl Drop for PersistPassthroughState {
    fn drop(&mut self) {
        if self.on_end.is_some() {
            if !self.forwarder.ended() {
                self.finalize(StreamEndReason::Disconnect);
            } else {
                self.take_on_end(StreamEndReason::Eof);
            }
        }
        // Dropping `upstream` cancels ProviderByteStream (DisconnectImpliesCancelled).
        self.upstream = None;
    }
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
