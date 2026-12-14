//! Explicit failover state machine mirroring `factory/specs/tla/failover/Failover.tla`.
//!
//! Variables match the TLA model: `attemptIdx`, `attemptsDone`, `firstByteCommitted`,
//! `switchedAfterCommit`, `terminal`. Transitions correspond to `Dispatch(outcome)`.

use router_core::contract;

/// Terminal label matching TLA `terminal` (empty string ⇒ still running).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailoverTerminal {
    /// `terminal = ""` — more dispatches allowed.
    Running,
    /// Success path.
    Ok,
    /// Budget exhausted after retryable failures.
    Exhausted,
    /// Non-retryable error before commit.
    NonRetryable,
    /// First byte already committed — no further failover.
    Committed,
}

impl FailoverTerminal {
    pub const fn as_tla(self) -> &'static str {
        match self {
            Self::Running => "",
            Self::Ok => "ok",
            Self::Exhausted => "exhausted",
            Self::NonRetryable => "non_retryable",
            Self::Committed => "committed",
        }
    }

    pub fn from_tla(s: &str) -> Option<Self> {
        Some(match s {
            "" => Self::Running,
            "ok" => Self::Ok,
            "exhausted" => Self::Exhausted,
            "non_retryable" => Self::NonRetryable,
            "committed" => Self::Committed,
            _ => return None,
        })
    }

    pub const fn is_done(self) -> bool {
        !matches!(self, Self::Running)
    }
}

/// Dispatch outcome labels from the TLA `Outcomes` set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailoverOutcome {
    Success,
    Retryable,
    NonRetryable,
    CommittedFail,
}

impl FailoverOutcome {
    pub const fn as_tla(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Retryable => "retryable",
            Self::NonRetryable => "non_retryable",
            Self::CommittedFail => "committed_fail",
        }
    }
}

/// Explicit machine state for [`crate::FailoverExecutor::execute`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverMachine {
    pub attempt_idx: usize,
    pub attempts_done: usize,
    pub first_byte_committed: bool,
    pub switched_after_commit: bool,
    pub terminal: FailoverTerminal,
    pub last_outcome: Option<FailoverOutcome>,
    pub max_dispatch: usize,
    /// When true, mirrors TLA `BuggyIgnoreCommit` (tests / tla-trace only).
    pub buggy_ignore_commit: bool,
}

impl FailoverMachine {
    pub fn new(max_dispatch: usize) -> Self {
        contract::requires(max_dispatch >= 1, "max_dispatch >= 1");
        Self {
            attempt_idx: 0,
            attempts_done: 0,
            first_byte_committed: false,
            switched_after_commit: false,
            terminal: FailoverTerminal::Running,
            last_outcome: None,
            max_dispatch,
            buggy_ignore_commit: false,
        }
    }

    /// Invariant: attempts stay within the TLA `MaxDispatch` budget.
    pub fn invariant_attempts_within_budget(&self) -> bool {
        self.attempts_done <= self.max_dispatch
    }

    /// Invariant: never dispatch again after first-byte commit (unless buggy mode).
    pub fn invariant_no_failover_after_commit(&self) -> bool {
        !self.switched_after_commit
    }

    /// Apply one TLA `Dispatch(outcome)` step. Returns false if already terminal
    /// or budget exhausted (DoneStutter).
    pub fn dispatch(&mut self, outcome: FailoverOutcome) -> bool {
        contract::invariant(
            self.invariant_attempts_within_budget(),
            "AttemptsWithinBudget",
        );
        if self.terminal.is_done() || self.attempt_idx >= self.max_dispatch {
            return false;
        }

        if self.first_byte_committed {
            self.switched_after_commit = true;
        }

        self.attempts_done = self.attempts_done.saturating_add(1);
        self.last_outcome = Some(outcome);

        match outcome {
            FailoverOutcome::Success => {
                self.first_byte_committed = true;
                self.terminal = FailoverTerminal::Ok;
            }
            FailoverOutcome::CommittedFail => {
                self.first_byte_committed = true;
                if self.buggy_ignore_commit {
                    self.attempt_idx = self.attempt_idx.saturating_add(1);
                    self.terminal = if self.attempt_idx >= self.max_dispatch {
                        FailoverTerminal::Exhausted
                    } else {
                        FailoverTerminal::Running
                    };
                } else {
                    self.terminal = FailoverTerminal::Committed;
                }
            }
            FailoverOutcome::NonRetryable => {
                if self.first_byte_committed && !self.buggy_ignore_commit {
                    self.terminal = FailoverTerminal::Committed;
                } else {
                    self.terminal = FailoverTerminal::NonRetryable;
                }
            }
            FailoverOutcome::Retryable => {
                if self.first_byte_committed && !self.buggy_ignore_commit {
                    self.terminal = FailoverTerminal::Committed;
                } else {
                    self.attempt_idx = self.attempt_idx.saturating_add(1);
                    self.terminal = if self.attempt_idx >= self.max_dispatch {
                        FailoverTerminal::Exhausted
                    } else {
                        FailoverTerminal::Running
                    };
                }
            }
        }

        contract::ensures(
            self.invariant_attempts_within_budget(),
            "AttemptsWithinBudget post",
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_commits_and_stops() {
        let mut m = FailoverMachine::new(3);
        assert!(m.dispatch(FailoverOutcome::Success));
        assert_eq!(m.terminal, FailoverTerminal::Ok);
        assert!(m.first_byte_committed);
        assert!(!m.dispatch(FailoverOutcome::Retryable));
    }

    #[test]
    fn retryable_then_exhausted() {
        let mut m = FailoverMachine::new(2);
        assert!(m.dispatch(FailoverOutcome::Retryable));
        assert_eq!(m.terminal, FailoverTerminal::Running);
        assert!(m.dispatch(FailoverOutcome::Retryable));
        assert_eq!(m.terminal, FailoverTerminal::Exhausted);
        assert!(m.invariant_attempts_within_budget());
        assert_eq!(m.attempts_done, 2);
        assert_eq!(m.attempt_idx, 2);
    }

    #[test]
    fn committed_fail_forbids_switch() {
        let mut m = FailoverMachine::new(3);
        assert!(m.dispatch(FailoverOutcome::CommittedFail));
        assert_eq!(m.terminal, FailoverTerminal::Committed);
        assert!(m.invariant_no_failover_after_commit());
        assert!(!m.dispatch(FailoverOutcome::Retryable));
    }

    #[test]
    fn retryable_after_commit_stops_when_not_buggy() {
        let mut m = FailoverMachine::new(3);
        m.first_byte_committed = true;
        assert!(m.dispatch(FailoverOutcome::Retryable));
        assert_eq!(m.terminal, FailoverTerminal::Committed);
        assert!(m.switched_after_commit);
        assert!(!m.invariant_no_failover_after_commit());
    }

    #[test]
    fn non_retryable_after_commit_is_committed() {
        let mut m = FailoverMachine::new(3);
        m.first_byte_committed = true;
        assert!(m.dispatch(FailoverOutcome::NonRetryable));
        assert_eq!(m.terminal, FailoverTerminal::Committed);
    }

    #[test]
    fn non_retryable_without_commit_is_non_retryable() {
        let mut m = FailoverMachine::new(3);
        assert!(m.dispatch(FailoverOutcome::NonRetryable));
        assert_eq!(m.terminal, FailoverTerminal::NonRetryable);
        assert!(!m.first_byte_committed);
    }

    #[test]
    fn retryable_after_commit_continues_when_buggy() {
        let mut m = FailoverMachine::new(3);
        m.buggy_ignore_commit = true;
        m.first_byte_committed = true;
        assert!(m.dispatch(FailoverOutcome::Retryable));
        assert_eq!(m.terminal, FailoverTerminal::Running);
        assert_eq!(m.attempt_idx, 1);
    }

    #[test]
    fn non_retryable_after_commit_stays_non_retryable_when_buggy() {
        let mut m = FailoverMachine::new(3);
        m.buggy_ignore_commit = true;
        m.first_byte_committed = true;
        assert!(m.dispatch(FailoverOutcome::NonRetryable));
        assert_eq!(m.terminal, FailoverTerminal::NonRetryable);
    }

    #[test]
    fn buggy_committed_fail_may_continue() {
        let mut m = FailoverMachine::new(2);
        m.buggy_ignore_commit = true;
        assert!(m.dispatch(FailoverOutcome::CommittedFail));
        assert_eq!(m.terminal, FailoverTerminal::Running);
        assert!(m.dispatch(FailoverOutcome::CommittedFail));
        assert_eq!(m.terminal, FailoverTerminal::Exhausted);
    }

    #[test]
    fn invariant_attempts_false_when_over_budget() {
        let mut m = FailoverMachine::new(1);
        m.attempts_done = 2;
        assert!(!m.invariant_attempts_within_budget());
    }

    #[test]
    fn terminal_tla_roundtrip() {
        for t in [
            FailoverTerminal::Running,
            FailoverTerminal::Ok,
            FailoverTerminal::Exhausted,
            FailoverTerminal::NonRetryable,
            FailoverTerminal::Committed,
        ] {
            assert_eq!(FailoverTerminal::from_tla(t.as_tla()), Some(t));
        }
        assert_eq!(
            FailoverTerminal::from_tla(""),
            Some(FailoverTerminal::Running)
        );
        assert_eq!(FailoverTerminal::from_tla("nope"), None);
    }

    #[test]
    fn outcome_as_tla_labels_are_distinct() {
        let labels: Vec<_> = [
            FailoverOutcome::Success,
            FailoverOutcome::Retryable,
            FailoverOutcome::NonRetryable,
            FailoverOutcome::CommittedFail,
        ]
        .into_iter()
        .map(FailoverOutcome::as_tla)
        .collect();
        assert_eq!(labels.len(), 4);
        for (i, a) in labels.iter().enumerate() {
            for (j, b) in labels.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b);
                }
            }
            assert!(!a.is_empty());
        }
    }
}
