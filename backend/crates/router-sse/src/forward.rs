//! Pass-through SSE forwarder with usage / TTFT observation.

use std::collections::VecDeque;
use std::pin::Pin;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream::Stream;
use futures_util::StreamExt;
use serde_json::Value;
use tokio::time::timeout;

use crate::error::SseError;
use crate::parse::{
    encode_comment, encode_frame, parse_event_with_multiline_data, SseFrame, SseParser,
};
use crate::sse_machine::{SseEndReason as MachineEndReason, SseLifecycleMachine};

/// Token usage extracted from streaming SSE payloads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// OpenAI `prompt_tokens_details.cached_tokens` (0 when absent).
    pub cached_tokens: u64,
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

/// Why an observing passthrough stream ended (mirrors TLA `endReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEndReason {
    /// Clean upstream EOF.
    Eof,
    /// Downstream / client dropped the body.
    Disconnect,
    /// Idle timeout cancelled upstream.
    Idle,
}

impl StreamEndReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Eof => "eof",
            Self::Disconnect => "disconnect",
            Self::Idle => "idle",
        }
    }
}

/// Byte/frame pass-through that preserves `text/event-stream` framing while
/// extracting usage and TTFT for telemetry.
#[derive(Debug)]
pub struct PassthroughForwarder {
    parser: SseParser,
    started: Instant,
    telemetry: StreamTelemetry,
    /// Explicit TLA-aligned lifecycle machine (`SseLifecycle`).
    machine: SseLifecycleMachine,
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
            machine: SseLifecycleMachine::new(u32::MAX),
        }
    }

    /// Observe upstream bytes and return the same bytes for client relay.
    pub fn observe(&mut self, chunk: Bytes) -> Result<Bytes, SseError> {
        if self.telemetry.ttft.is_none() && !chunk.is_empty() {
            self.telemetry.ttft = Some(self.started.elapsed());
        }
        let frames = self.parser.push(&chunk)?;
        let saw = !frames.is_empty();
        for frame in frames {
            self.note_frame(&frame);
        }
        if saw {
            let _ = self.machine.observe_frame();
            tla_sse_event(
                "ObserveFrame",
                self.machine.upstream.as_tla(),
                self.machine.client.as_tla(),
                self.telemetry.usage.map(|u| u.output_tokens).unwrap_or(0),
                self.telemetry.terminal_seen,
                self.telemetry.framed,
                self.machine.records,
                self.machine.ended,
                self.machine.end_reason.as_tla(),
            );
        }
        Ok(chunk)
    }

    /// Flush a complete trailing frame at clean EOF and persist usage once.
    ///
    /// Always finalizes (`mark_end`) even when the trailing flush fails, so a
    /// framed stream cannot exit with `records == 0` (`MustPersistFramed`).
    pub fn finish(&mut self) -> Result<Option<Bytes>, SseError> {
        let result = match self.parser.finish() {
            Ok(Some(frame)) => {
                self.note_frame(&frame);
                Ok(Some(encode_observed_frame(&frame)))
            }
            Ok(None) => Ok(None),
            Err(err) => Err(err),
        };
        self.mark_end(StreamEndReason::Eof);
        result
    }

    /// Finalize on client disconnect (cancel upstream elsewhere via Drop).
    ///
    /// Persists telemetry when any framed payload was observed (`MustPersistFramed`).
    pub fn note_disconnect(&mut self) {
        self.mark_end(StreamEndReason::Disconnect);
    }

    /// Finalize on idle timeout.
    pub fn note_idle(&mut self) {
        self.mark_end(StreamEndReason::Idle);
    }

    /// Record a client disconnect for TLA+ trace validation (feature `tla-trace`).
    pub fn tla_note_disconnect(&mut self) {
        self.note_disconnect();
    }

    /// Record an idle timeout end for TLA+ trace validation (feature `tla-trace`).
    pub fn tla_note_idle(&mut self) {
        self.note_idle();
    }

    /// Borrow collected telemetry.
    pub fn telemetry(&self) -> &StreamTelemetry {
        &self.telemetry
    }

    /// Take telemetry by value.
    pub fn into_telemetry(self) -> StreamTelemetry {
        self.telemetry
    }

    /// Whether this stream has already been finalized.
    pub fn ended(&self) -> bool {
        self.machine.ended
    }

    /// Modeled `TelemetrySink::record` count for this stream (0 or 1).
    pub fn records(&self) -> u64 {
        self.machine.records
    }

    /// Borrow the explicit SSE lifecycle machine (TLA `SseLifecycle`).
    pub fn machine(&self) -> &SseLifecycleMachine {
        &self.machine
    }

    /// True when end-of-stream should call `TelemetrySink::record`.
    ///
    /// Matches TLA `PersistTelemetry=TRUE`: always on clean EOF; on disconnect /
    /// idle only when framed.
    pub fn should_persist(&self) -> bool {
        self.machine.records >= 1
    }

    fn mark_end(&mut self, reason: StreamEndReason) {
        if self.machine.ended {
            return;
        }
        self.machine.framed = self.telemetry.framed;
        self.machine.terminal_seen = self.telemetry.terminal_seen;
        let applied = match reason {
            StreamEndReason::Eof => {
                self.machine.frames_left = 0;
                self.machine.clean_eof()
            }
            StreamEndReason::Disconnect => self.machine.client_disconnect(),
            StreamEndReason::Idle => self.machine.idle_timeout(),
        };
        debug_assert!(
            applied,
            "SSE lifecycle transition must apply for {reason:?}"
        );
        let _ = (applied, MachineEndReason::None);
        debug_assert!(self.machine.invariant_at_most_one_record());
        debug_assert!(self.machine.invariant_must_persist_framed());
        debug_assert!(self.machine.invariant_disconnect_implies_cancelled());
        tla_sse_end(
            reason.as_str(),
            self.telemetry.usage.map(|u| u.output_tokens).unwrap_or(0),
            self.telemetry.terminal_seen,
            self.telemetry.framed,
            self.machine.records,
        );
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

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn tla_sse_event(
    event: &str,
    upstream: &str,
    client: &str,
    usage: u64,
    terminal_seen: bool,
    framed: bool,
    records: u64,
    ended: bool,
    end_reason: &str,
) {
    #[cfg(feature = "tla-trace")]
    {
        use serde_json::json;
        router_tla_trace::emit(
            event,
            "sse",
            router_tla_trace::fields_from(&[
                ("upstream", json!(upstream)),
                ("client", json!(client)),
                ("usage", json!(usage)),
                ("terminalSeen", json!(terminal_seen)),
                ("framed", json!(framed)),
                ("records", json!(records)),
                ("ended", json!(ended)),
                ("endReason", json!(end_reason)),
            ]),
        );
    }
    #[cfg(not(feature = "tla-trace"))]
    {
        let _ = (
            event,
            upstream,
            client,
            usage,
            terminal_seen,
            framed,
            records,
            ended,
            end_reason,
        );
    }
}

#[inline(always)]
fn tla_sse_end(reason: &str, usage: u64, terminal_seen: bool, framed: bool, records: u64) {
    let (event, upstream, client) = match reason {
        "disconnect" => ("ClientDisconnect", "cancelled", "disconnected"),
        "idle" => ("IdleTimeout", "cancelled", "connected"),
        _ => ("CleanEof", "eof", "connected"),
    };
    // PersistTelemetry=TRUE: records is 1 when usage must be sunk (issue #42).
    tla_sse_event(
        event,
        upstream,
        client,
        usage,
        terminal_seen,
        framed,
        records,
        true,
        reason,
    );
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
    // Prefer Go-parity multiline join semantics for the frame payload so
    // usage JSON split across `data:` lines is still accounted for.
    let joined = parse_event_with_multiline_data(&frame.raw);
    let payload = joined
        .data
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(frame.data.trim());
    extract_usage_from_json(payload)
}

fn extract_usage_from_json(payload: &str) -> Option<StreamUsage> {
    let value: Value = serde_json::from_str(payload.trim()).ok()?;
    if let Some(usage) = value.get("usage") {
        if let Some(input) = usage.get("prompt_tokens").and_then(Value::as_u64) {
            let output = usage
                .get("completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            return Some(StreamUsage {
                input_tokens: input,
                output_tokens: output,
                cached_tokens: openai_cached_tokens(usage),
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
                cached_tokens: openai_cached_tokens(usage),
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
                cached_tokens: 0,
            });
        }
    }
    None
}

fn openai_cached_tokens(usage: &Value) -> u64 {
    for key in ["prompt_tokens_details", "input_tokens_details"] {
        if let Some(cached) = usage
            .get(key)
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
        {
            return cached;
        }
    }
    0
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

#[cfg(test)]
mod tests {
    use super::*;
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
                output_tokens: 2,
                cached_tokens: 0
            })
        );
    }

    #[test]
    fn extracts_openai_usage_from_multiline_sse_data() {
        // Upstream #3214: usage JSON split across data: lines must still account.
        let mut f = PassthroughForwarder::new();
        let chunk = Bytes::from_static(
            b"data: {\ndata: \"usage\":{\"prompt_tokens\":100,\"completion_tokens\":30,\"prompt_tokens_details\":{\"cached_tokens\":80}}}\n\n",
        );
        let _ = f.observe(chunk).unwrap();
        assert_eq!(
            f.telemetry().usage,
            Some(StreamUsage {
                input_tokens: 100,
                output_tokens: 30,
                cached_tokens: 80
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
                output_tokens: 5,
                cached_tokens: 0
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

    #[test]
    fn finish_replays_trailing_done_and_marks_terminal() {
        let mut f = PassthroughForwarder::new();
        // Non-JSON / non-DONE trailing buffer must stay pending.
        let _ = f
            .observe(Bytes::from_static(b"data: still-streaming"))
            .unwrap();
        assert!(f.finish().unwrap().is_none());

        let mut f = PassthroughForwarder::new();
        let _ = f.observe(Bytes::from_static(b"data: [DONE]")).unwrap();
        let replayed = f.finish().unwrap().expect("trailing DONE");
        assert_eq!(replayed, Bytes::from_static(b"data: [DONE]\n\n"));
        assert!(f.telemetry().terminal_seen);
        assert!(f.telemetry().framed);
        let tel = f.into_telemetry();
        assert!(tel.terminal_seen);
    }

    #[test]
    fn comment_only_frames_count_as_framed_not_terminal() {
        let mut f = PassthroughForwarder::new();
        let _ = f.observe(Bytes::from_static(b": keepalive\n\n")).unwrap();
        assert!(f.telemetry().framed);
        assert!(!f.telemetry().terminal_seen);
    }

    #[test]
    fn usage_ignores_zero_token_anthropic_blocks() {
        let mut f = PassthroughForwarder::new();
        let _ = f
            .observe(Bytes::from_static(
                b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"x\",\"content\":[],\"usage\":{\"input_tokens\":0,\"output_tokens\":0}}}\n\n",
            ))
            .unwrap();
        assert!(f.telemetry().usage.is_none());

        let _ = f
            .observe(Bytes::from_static(
                b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":0,\"output_tokens\":3}}\n\n",
            ))
            .unwrap();
        assert_eq!(
            f.telemetry().usage,
            Some(StreamUsage {
                input_tokens: 0,
                output_tokens: 3,
                cached_tokens: 0
            })
        );
    }

    #[test]
    fn note_frame_marks_done_and_message_stop_terminal_only() {
        let mut f = PassthroughForwarder::new();
        let _ = f
            .observe(Bytes::from_static(
                b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n",
            ))
            .unwrap();
        assert!(f.telemetry().framed);
        assert!(!f.telemetry().terminal_seen);

        let _ = f.observe(Bytes::from_static(b"data: [DONE]\n\n")).unwrap();
        assert!(f.telemetry().terminal_seen);

        let mut f2 = PassthroughForwarder::new();
        let _ = f2
            .observe(Bytes::from_static(b"data: {\"type\":\"message_stop\"}\n\n"))
            .unwrap();
        assert!(f2.telemetry().terminal_seen);
        assert!(f2.telemetry().framed);
    }

    #[test]
    fn anthropic_top_level_usage_requires_nonzero_tokens() {
        let mut f = PassthroughForwarder::new();
        let _ = f
            .observe(Bytes::from_static(
                b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"input_tokens\":0,\"output_tokens\":0}}\n\n",
            ))
            .unwrap();
        assert!(f.telemetry().usage.is_none());

        let _ = f
            .observe(Bytes::from_static(
                b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}\n\n",
            ))
            .unwrap();
        assert_eq!(
            f.telemetry().usage,
            Some(StreamUsage {
                input_tokens: 2,
                output_tokens: 0,
                cached_tokens: 0
            })
        );
    }

    #[test]
    fn stream_end_reason_as_str_labels() {
        assert_eq!(StreamEndReason::Eof.as_str(), "eof");
        assert_eq!(StreamEndReason::Disconnect.as_str(), "disconnect");
        assert_eq!(StreamEndReason::Idle.as_str(), "idle");
    }

    #[test]
    fn note_idle_persists_when_framed() {
        let mut empty = PassthroughForwarder::new();
        empty.note_idle();
        assert!(empty.ended());
        assert_eq!(empty.records(), 0);

        let mut framed = PassthroughForwarder::new();
        let _ = framed
            .observe(Bytes::from_static(
                b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
            ))
            .unwrap();
        framed.note_idle();
        assert_eq!(framed.records(), 1);
    }

    #[tokio::test]
    async fn passthrough_with_persist_records_on_idle() {
        use std::sync::{Arc, Mutex};

        let seen = Arc::new(Mutex::new(None));
        let seen_c = Arc::clone(&seen);
        let upstream = stream::iter(vec![Ok::<Bytes, String>(Bytes::from_static(
            b"data: {\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":1}}\n\n",
        ))])
        .chain(futures_util::stream::pending());
        let mut s = Box::pin(passthrough_with_persist(
            upstream,
            Duration::from_millis(30),
            move |reason, tel, records| {
                *seen_c.lock().unwrap() = Some((reason, tel.framed, records));
            },
        ));
        let _ = s.next().await.unwrap().unwrap();
        let idle = s.next().await.expect("idle error item");
        assert!(idle.is_err());
        drop(s);

        let guard = seen.lock().unwrap();
        let (reason, framed, records) = guard.as_ref().expect("on_end fired");
        assert_eq!(*reason, StreamEndReason::Idle);
        assert!(*framed);
        assert_eq!(*records, 1);
    }

    #[test]
    fn finish_persists_exactly_once_even_without_usage_frame() {
        let mut f = PassthroughForwarder::new();
        let _ = f
            .observe(Bytes::from_static(
                b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n",
            ))
            .unwrap();
        assert!(!f.ended());
        assert_eq!(f.records(), 0);
        let _ = f.finish().unwrap();
        assert!(f.ended());
        assert_eq!(f.records(), 1);
        assert!(f.should_persist());
        // Second finalize is a no-op (AtMostOneRecord).
        f.note_disconnect();
        assert_eq!(f.records(), 1);
    }

    #[test]
    fn finish_marks_end_even_when_trailing_flush_fails() {
        let mut f = PassthroughForwarder::new();
        let _ = f
            .observe(Bytes::from_static(
                b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
            ))
            .unwrap();
        // Incomplete UTF-8 trailing buffer makes parser.finish() error.
        let _ = f.observe(Bytes::from(vec![0x80])).unwrap();
        let err = f.finish().expect_err("trailing flush must fail");
        assert!(
            matches!(err, SseError::Parse(_)),
            "expected utf-8 parse error, got {err:?}"
        );
        assert!(f.ended());
        assert_eq!(
            f.records(),
            1,
            "framed stream must still persist on finish Err"
        );
    }

    #[test]
    fn disconnect_persists_only_when_framed() {
        let mut empty = PassthroughForwarder::new();
        empty.note_disconnect();
        assert!(empty.ended());
        assert_eq!(empty.records(), 0);
        assert!(!empty.should_persist());

        let mut framed = PassthroughForwarder::new();
        let _ = framed
            .observe(Bytes::from_static(
                b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\n",
            ))
            .unwrap();
        framed.note_disconnect();
        assert_eq!(framed.records(), 1);
        assert_eq!(
            framed.telemetry().usage,
            Some(StreamUsage {
                input_tokens: 1,
                output_tokens: 2,
                cached_tokens: 0
            })
        );
    }

    #[tokio::test]
    async fn passthrough_with_persist_records_on_eof() {
        use std::sync::{Arc, Mutex};

        let seen = Arc::new(Mutex::new(None));
        let seen_c = Arc::clone(&seen);
        let upstream = stream::iter(vec![Ok::<Bytes, String>(Bytes::from_static(
            b"data: {\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":4}}\n\n",
        ))]);
        let mut s = Box::pin(passthrough_with_persist(
            upstream,
            Duration::from_secs(5),
            move |reason, tel, records| {
                *seen_c.lock().unwrap() = Some((reason, tel, records));
            },
        ));
        let chunk = s.next().await.unwrap().unwrap();
        assert!(!chunk.is_empty());
        assert!(s.next().await.is_none());
        drop(s);

        let guard = seen.lock().unwrap();
        let (reason, tel, records) = guard.as_ref().expect("on_end fired");
        assert_eq!(*reason, StreamEndReason::Eof);
        assert_eq!(*records, 1);
        assert_eq!(
            tel.usage,
            Some(StreamUsage {
                input_tokens: 3,
                output_tokens: 4,
                cached_tokens: 0
            })
        );
    }

    #[tokio::test]
    async fn passthrough_with_persist_records_on_disconnect_when_framed() {
        use std::sync::{Arc, Mutex};

        let seen = Arc::new(Mutex::new(None));
        let seen_c = Arc::clone(&seen);
        let upstream = stream::iter(vec![
            Ok::<Bytes, String>(Bytes::from_static(
                b"data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
            )),
            Ok(Bytes::from_static(b"data: [DONE]\n\n")),
        ]);
        let mut s = Box::pin(passthrough_with_persist(
            upstream,
            Duration::from_secs(5),
            move |reason, tel, records| {
                *seen_c.lock().unwrap() = Some((reason, tel.framed, records));
            },
        ));
        let _ = s.next().await.unwrap().unwrap();
        drop(s); // client disconnect mid-stream

        let guard = seen.lock().unwrap();
        let (reason, framed, records) = guard.as_ref().expect("on_end fired");
        assert_eq!(*reason, StreamEndReason::Disconnect);
        assert!(*framed);
        assert_eq!(*records, 1);
    }
}
