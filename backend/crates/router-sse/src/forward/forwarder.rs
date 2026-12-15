//! Pass-through SSE forwarder with usage / TTFT observation.

use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::error::SseError;
use crate::parse::{encode_comment, encode_frame, SseFrame, SseParser};
use crate::sse_machine::{SseEndReason as MachineEndReason, SseLifecycleMachine};

use super::tla::{tla_sse_end, tla_sse_event};
use super::usage::{extract_usage_from_frame, StreamUsage};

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
    pub(crate) fn as_str(self) -> &'static str {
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

fn encode_observed_frame(frame: &SseFrame) -> Bytes {
    if frame.is_comment_only() {
        let comment = frame.comments.first().map(String::as_str).unwrap_or("");
        return encode_comment(comment);
    }
    encode_frame(frame.event.as_deref(), &frame.data)
}
