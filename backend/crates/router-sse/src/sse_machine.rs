//! Explicit SSE lifecycle state machine mirroring
//! `factory/specs/tla/sse_lifecycle/SseLifecycle.tla`.

/// Upstream body status (`upstream` in TLA).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UpstreamState {
    Open,
    Cancelled,
    Eof,
}

impl UpstreamState {
    pub const fn as_tla(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Cancelled => "cancelled",
            Self::Eof => "eof",
        }
    }
}

/// Downstream client status (`client` in TLA).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientState {
    Connected,
    Disconnected,
}

impl ClientState {
    pub const fn as_tla(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Disconnected => "disconnected",
        }
    }
}

/// End reason label (`endReason` in TLA).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SseEndReason {
    None,
    Eof,
    Disconnect,
    Idle,
}

impl SseEndReason {
    pub const fn as_tla(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Eof => "eof",
            Self::Disconnect => "disconnect",
            Self::Idle => "idle",
        }
    }
}

/// Production semantics: `CancelOnDisconnect=TRUE`, `PersistTelemetry=TRUE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseLifecycleMachine {
    pub upstream: UpstreamState,
    pub client: ClientState,
    pub frames_left: u32,
    pub framed: bool,
    pub terminal_seen: bool,
    pub records: u64,
    pub ended: bool,
    pub end_reason: SseEndReason,
    pub cancel_on_disconnect: bool,
    pub persist_telemetry: bool,
}

impl SseLifecycleMachine {
    pub fn new(max_frames: u32) -> Self {
        Self {
            upstream: UpstreamState::Open,
            client: ClientState::Connected,
            frames_left: max_frames,
            framed: false,
            terminal_seen: false,
            records: 0,
            ended: false,
            end_reason: SseEndReason::None,
            cancel_on_disconnect: true,
            persist_telemetry: true,
        }
    }

    /// TLA `ObserveFrame`.
    pub fn observe_frame(&mut self) -> bool {
        if self.ended
            || self.client != ClientState::Connected
            || self.upstream != UpstreamState::Open
            || self.frames_left == 0
        {
            return false;
        }
        self.frames_left -= 1;
        self.framed = true;
        self.terminal_seen = self.frames_left == 0;
        true
    }

    /// TLA `CleanEof`.
    pub fn clean_eof(&mut self) -> bool {
        if self.ended
            || self.client != ClientState::Connected
            || self.upstream != UpstreamState::Open
            || self.frames_left != 0
        {
            return false;
        }
        self.upstream = UpstreamState::Eof;
        self.ended = true;
        self.end_reason = SseEndReason::Eof;
        if self.persist_telemetry {
            self.records = self.records.saturating_add(1);
        }
        true
    }

    /// TLA `ClientDisconnect`.
    pub fn client_disconnect(&mut self) -> bool {
        if self.ended || self.client != ClientState::Connected {
            return false;
        }
        self.client = ClientState::Disconnected;
        self.ended = true;
        self.end_reason = SseEndReason::Disconnect;
        if self.cancel_on_disconnect {
            self.upstream = UpstreamState::Cancelled;
        }
        if self.persist_telemetry && self.framed {
            self.records = self.records.saturating_add(1);
        }
        true
    }

    /// TLA `IdleTimeout`.
    pub fn idle_timeout(&mut self) -> bool {
        if self.ended || self.client != ClientState::Connected {
            return false;
        }
        self.ended = true;
        self.end_reason = SseEndReason::Idle;
        if self.cancel_on_disconnect {
            self.upstream = UpstreamState::Cancelled;
        }
        if self.persist_telemetry && self.framed {
            self.records = self.records.saturating_add(1);
        }
        true
    }

    /// TLA `DisconnectImpliesCancelled` (production).
    pub fn invariant_disconnect_implies_cancelled(&self) -> bool {
        if self.end_reason == SseEndReason::Disconnect && self.cancel_on_disconnect {
            self.upstream == UpstreamState::Cancelled
        } else {
            true
        }
    }

    /// TLA `AtMostOneRecord`.
    pub fn invariant_at_most_one_record(&self) -> bool {
        self.records <= 1
    }

    /// TLA `MustPersistFramed` under PersistTelemetry.
    pub fn invariant_must_persist_framed(&self) -> bool {
        if self.persist_telemetry && self.ended && self.framed {
            self.records >= 1
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observe_then_eof_persists_once() {
        let mut m = SseLifecycleMachine::new(1);
        assert!(m.observe_frame());
        assert!(m.terminal_seen, "last frame sets terminal_seen");
        assert!(m.clean_eof());
        assert_eq!(m.records, 1);
        assert!(m.invariant_at_most_one_record());
        assert!(m.invariant_must_persist_framed());
        assert!(!m.observe_frame());
        assert!(!m.clean_eof());
    }

    #[test]
    fn observe_marks_terminal_only_on_last_frame() {
        let mut m = SseLifecycleMachine::new(2);
        assert!(m.observe_frame());
        assert!(!m.terminal_seen);
        assert_eq!(m.frames_left, 1);
        assert!(m.observe_frame());
        assert!(m.terminal_seen);
        assert_eq!(m.frames_left, 0);
    }

    #[test]
    fn observe_rejects_when_ended_or_empty() {
        let mut m = SseLifecycleMachine::new(0);
        assert!(!m.observe_frame());
        let mut m = SseLifecycleMachine::new(1);
        m.client = ClientState::Disconnected;
        assert!(!m.observe_frame());
        let mut m = SseLifecycleMachine::new(1);
        m.upstream = UpstreamState::Eof;
        assert!(!m.observe_frame());
        let mut m = SseLifecycleMachine::new(1);
        m.ended = true;
        assert!(!m.observe_frame());
    }

    #[test]
    fn clean_eof_requires_zero_frames_left() {
        let mut m = SseLifecycleMachine::new(2);
        assert!(!m.clean_eof());
        assert!(m.observe_frame());
        assert!(!m.clean_eof());
        assert!(m.observe_frame());
        assert!(m.clean_eof());
        assert_eq!(m.upstream, UpstreamState::Eof);
        assert_eq!(m.end_reason, SseEndReason::Eof);
    }

    #[test]
    fn clean_eof_rejects_each_illegal_precondition() {
        // frames_left == 0, but client disconnected → must refuse.
        let mut m = SseLifecycleMachine::new(0);
        m.client = ClientState::Disconnected;
        assert!(!m.clean_eof());
        // frames_left == 0, but upstream already eof → must refuse.
        let mut m = SseLifecycleMachine::new(0);
        m.upstream = UpstreamState::Eof;
        assert!(!m.clean_eof());
        // frames_left == 0, but already ended → must refuse.
        let mut m = SseLifecycleMachine::new(0);
        m.ended = true;
        assert!(!m.clean_eof());
    }

    #[test]
    fn disconnect_and_idle_reject_when_already_ended_or_disconnected() {
        let mut m = SseLifecycleMachine::new(1);
        m.client = ClientState::Disconnected;
        assert!(!m.client_disconnect());
        assert!(!m.idle_timeout());
        let mut m = SseLifecycleMachine::new(1);
        m.ended = true;
        assert!(!m.client_disconnect());
        assert!(!m.idle_timeout());
    }

    #[test]
    fn disconnect_cancels_and_persists_when_framed() {
        let mut m = SseLifecycleMachine::new(2);
        assert!(m.observe_frame());
        assert!(m.client_disconnect());
        assert_eq!(m.upstream, UpstreamState::Cancelled);
        assert_eq!(m.records, 1);
        assert!(m.invariant_disconnect_implies_cancelled());
        assert!(!m.client_disconnect());
        assert!(!m.idle_timeout());
    }

    #[test]
    fn idle_without_frames_does_not_persist() {
        let mut m = SseLifecycleMachine::new(2);
        assert!(m.idle_timeout());
        assert_eq!(m.records, 0);
        assert!(m.invariant_must_persist_framed());
        assert_eq!(m.upstream, UpstreamState::Cancelled);
        assert_eq!(m.end_reason, SseEndReason::Idle);
    }

    #[test]
    fn disconnect_without_cancel_keeps_upstream_open() {
        let mut m = SseLifecycleMachine::new(1);
        m.cancel_on_disconnect = false;
        assert!(m.client_disconnect());
        assert_eq!(m.upstream, UpstreamState::Open);
        // Production invariant only requires cancel when flag is true.
        assert!(m.invariant_disconnect_implies_cancelled());
        // Flag off + disconnect + open upstream would violate the TLA property
        // when cancel_on_disconnect is forced true:
        m.cancel_on_disconnect = true;
        assert!(!m.invariant_disconnect_implies_cancelled());
    }

    #[test]
    fn must_persist_framed_fails_when_records_missing() {
        let mut m = SseLifecycleMachine::new(1);
        m.ended = true;
        m.framed = true;
        m.persist_telemetry = true;
        m.records = 0;
        assert!(!m.invariant_must_persist_framed());
        m.records = 2;
        assert!(!m.invariant_at_most_one_record());
    }

    #[test]
    fn as_tla_labels_are_stable() {
        assert_eq!(UpstreamState::Open.as_tla(), "open");
        assert_eq!(UpstreamState::Cancelled.as_tla(), "cancelled");
        assert_eq!(UpstreamState::Eof.as_tla(), "eof");
        assert_eq!(ClientState::Connected.as_tla(), "connected");
        assert_eq!(ClientState::Disconnected.as_tla(), "disconnected");
        assert_eq!(SseEndReason::None.as_tla(), "");
        assert_eq!(SseEndReason::Eof.as_tla(), "eof");
        assert_eq!(SseEndReason::Disconnect.as_tla(), "disconnect");
        assert_eq!(SseEndReason::Idle.as_tla(), "idle");
        assert_ne!(UpstreamState::Open.as_tla(), UpstreamState::Eof.as_tla());
        assert_ne!(
            SseEndReason::Disconnect.as_tla(),
            SseEndReason::Idle.as_tla()
        );
    }
}
