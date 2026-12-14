//! Explicit session-pin worker state machine mirroring
//! `factory/specs/tla/session_pin/SessionPin.tla` (`pc` per worker).

use crate::contract;

/// Per-worker program counter from the TLA model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionPinPc {
    Idle,
    Loaded,
    Touched,
    Deleting,
    Done,
}

impl SessionPinPc {
    pub const fn as_tla(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Loaded => "loaded",
            Self::Touched => "touched",
            Self::Deleting => "deleting",
            Self::Done => "done",
        }
    }

    pub fn from_tla(s: &str) -> Option<Self> {
        Some(match s {
            "idle" => Self::Idle,
            "loaded" => Self::Loaded,
            "touched" => Self::Touched,
            "deleting" => Self::Deleting,
            "done" => Self::Done,
            _ => return None,
        })
    }
}

/// Sticky-refresh steps aligned with TLA actions `Load` / `Decide` / `Upsert` / `DeletePin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionPinStep {
    Load,
    Decide,
    Upsert,
    DeletePin,
    MarkIneligible,
}

/// One worker's sticky pin refresh machine (CAS path, `UseCompareAndSwap = TRUE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPinMachine {
    pub pc: SessionPinPc,
    pub local_count: u64,
    pub local_seen: u64,
    pub pin_present: bool,
}

impl SessionPinMachine {
    pub fn new() -> Self {
        Self {
            pc: SessionPinPc::Idle,
            local_count: 0,
            local_seen: 0,
            pin_present: true,
        }
    }

    /// Apply a named step; returns false on illegal transitions.
    pub fn step(&mut self, step: SessionPinStep) -> bool {
        let next = match (self.pc, step) {
            (SessionPinPc::Idle, SessionPinStep::Load) => SessionPinPc::Loaded,
            (SessionPinPc::Loaded, SessionPinStep::Decide) => SessionPinPc::Touched,
            (SessionPinPc::Loaded, SessionPinStep::MarkIneligible) => SessionPinPc::Deleting,
            (SessionPinPc::Touched, SessionPinStep::Upsert) => {
                // Successful CAS → done; failed CAS retries from idle (TLA).
                SessionPinPc::Done
            }
            (SessionPinPc::Deleting, SessionPinStep::DeletePin) => {
                self.pin_present = false;
                SessionPinPc::Done
            }
            // Failed CAS: Upsert from Touched that loses → idle (caller retries).
            (SessionPinPc::Touched, SessionPinStep::Load) => SessionPinPc::Idle,
            _ => return false,
        };
        self.pc = next;
        contract::invariant(
            SessionPinPc::from_tla(self.pc.as_tla()) == Some(self.pc),
            "pc label round-trips",
        );
        true
    }

    /// Record a lost CAS: emit Upsert semantics then return to Idle for retry.
    pub fn cas_lost_retry(&mut self) {
        contract::requires(self.pc == SessionPinPc::Touched, "CAS only after Decide");
        self.pc = SessionPinPc::Idle;
    }
}

impl Default for SessionPinMachine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_cas_path() {
        let mut m = SessionPinMachine::new();
        assert!(m.step(SessionPinStep::Load));
        assert_eq!(m.pc, SessionPinPc::Loaded);
        assert!(m.step(SessionPinStep::Decide));
        assert_eq!(m.pc, SessionPinPc::Touched);
        assert!(m.step(SessionPinStep::Upsert));
        assert_eq!(m.pc, SessionPinPc::Done);
    }

    #[test]
    fn ineligible_deletes() {
        let mut m = SessionPinMachine::new();
        assert!(m.step(SessionPinStep::Load));
        assert!(m.step(SessionPinStep::MarkIneligible));
        assert!(m.step(SessionPinStep::DeletePin));
        assert!(!m.pin_present);
        assert_eq!(m.pc, SessionPinPc::Done);
    }

    #[test]
    fn cas_lost_returns_to_idle() {
        let mut m = SessionPinMachine::new();
        assert!(m.step(SessionPinStep::Load));
        assert!(m.step(SessionPinStep::Decide));
        m.cas_lost_retry();
        assert_eq!(m.pc, SessionPinPc::Idle);
    }

    #[test]
    fn touched_load_resets_to_idle_for_retry() {
        let mut m = SessionPinMachine::new();
        assert!(m.step(SessionPinStep::Load));
        assert!(m.step(SessionPinStep::Decide));
        assert!(m.step(SessionPinStep::Load));
        assert_eq!(m.pc, SessionPinPc::Idle);
    }

    #[test]
    fn illegal_transition_rejected() {
        let mut m = SessionPinMachine::new();
        assert!(!m.step(SessionPinStep::Upsert));
        assert!(!m.step(SessionPinStep::DeletePin));
        assert!(!m.step(SessionPinStep::Decide));
    }

    #[test]
    fn pc_tla_roundtrip() {
        for pc in [
            SessionPinPc::Idle,
            SessionPinPc::Loaded,
            SessionPinPc::Touched,
            SessionPinPc::Deleting,
            SessionPinPc::Done,
        ] {
            assert_eq!(SessionPinPc::from_tla(pc.as_tla()), Some(pc));
        }
        assert_eq!(SessionPinPc::from_tla("idle"), Some(SessionPinPc::Idle));
        assert_eq!(SessionPinPc::from_tla("nope"), None);
    }
}
