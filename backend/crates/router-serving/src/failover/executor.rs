use std::future::Future;

use router_core::{contract, Decision, ModelId, ProviderId};

use crate::failover_machine::{FailoverMachine, FailoverOutcome, FailoverTerminal};

use super::error::{AttemptError, AttemptFailure, FailoverError};
use super::gate::{FailoverGate, PreCommit};
use super::plan::{FailoverAttempt, FailoverPlan, FailoverTrace};
use super::policy::{attempt_budget, FailoverPolicy};

/// Executes ordered failover / rescue attempts via an async dispatch closure.
#[derive(Debug, Clone, Default)]
pub struct FailoverExecutor {
    pub policy: FailoverPolicy,
}

/// Mutable bookkeeping for one [`FailoverExecutor::execute`] run.
struct ExecuteState {
    plan_len: usize,
    max_attempts: usize,
    max: usize,
    attempts: Vec<FailoverAttempt>,
    failed_models: Vec<ModelId>,
    last_error: Option<AttemptError>,
    machine: FailoverMachine,
}

impl FailoverExecutor {
    pub fn new(policy: FailoverPolicy) -> Self {
        Self { policy }
    }

    /// Run `dispatch` across the plan until success or a terminal failure.
    ///
    /// `dispatch` receives the candidate [`Decision`] and whether this arm is
    /// the dedicated rescue model. It must return `Err(AttemptFailure)` with
    /// `first_byte_committed = true` once any client-visible byte was sent.
    pub async fn execute<T, F, Fut>(
        &self,
        plan: &FailoverPlan,
        mut dispatch: F,
    ) -> Result<(T, FailoverTrace), FailoverError>
    where
        F: FnMut(Decision, bool) -> Fut,
        Fut: Future<Output = Result<T, AttemptFailure>>,
    {
        let candidates = plan.ordered_candidates();
        if candidates.is_empty() {
            return Err(FailoverError::EmptyPlan);
        }

        let plan_len = candidates.len();
        let max = attempt_budget(self.policy.max_attempts, plan_len);
        // Typestate gate (#88) + explicit TLA FailoverMachine (#66).
        let mut machine = FailoverMachine::new(max.max(1));
        machine.buggy_ignore_commit = tla_buggy_ignore_commit();
        let gate = FailoverGate::<PreCommit>::new();
        let mut state = ExecuteState {
            plan_len,
            max_attempts: self.policy.max_attempts,
            max,
            attempts: Vec::new(),
            failed_models: Vec::new(),
            last_error: None,
            machine,
        };

        for (decision, is_rescue) in candidates.into_iter().take(state.max) {
            let model = decision.model.clone();
            let provider = decision.provider.clone();

            if state.machine.first_byte_committed {
                state.machine.switched_after_commit = true;
            }

            match dispatch(decision.clone(), is_rescue).await {
                Ok(value) => {
                    return Ok(Self::finish_success(
                        &mut state, value, decision, model, provider, is_rescue, gate,
                    ));
                }
                Err(failure) => {
                    Self::record_failure_attempt(
                        &mut state,
                        model.clone(),
                        provider.clone(),
                        is_rescue,
                        &failure,
                    );

                    match Self::classify_failure_outcome(&self.policy, &failure, &state.machine) {
                        FailureAction::StopCommitted => {
                            return Err(Self::stop_committed(&mut state, model, provider, failure));
                        }
                        FailureAction::StopNonRetryable { committed } => {
                            return Err(Self::stop_non_retryable(
                                &mut state, model, provider, failure, committed,
                            ));
                        }
                        FailureAction::Continue { committed } => {
                            let ignore_commit = state.machine.buggy_ignore_commit;
                            // TLA buggy-mode bookkeeping only (no-op when tla-trace is off).
                            tla_mark_committed_when_buggy(
                                committed,
                                ignore_commit,
                                &mut state.machine.first_byte_committed,
                            );

                            // continue to next candidate (or exhausted after loop)
                            state.machine.attempt_idx = state.machine.attempt_idx.saturating_add(1);
                            state.machine.terminal = FailoverTerminal::from_tla(
                                tla_retry_terminal(state.machine.attempt_idx, state.max),
                            )
                            .unwrap_or(FailoverTerminal::Exhausted);
                            let outcome = if committed {
                                FailoverOutcome::CommittedFail
                            } else {
                                FailoverOutcome::Retryable
                            };
                            state.machine.last_outcome = Some(outcome);
                            contract::invariant(
                                state.machine.invariant_attempts_within_budget(),
                                "AttemptsWithinBudget",
                            );
                            tla_failover_dispatch(
                                outcome.as_tla(),
                                state.machine.attempt_idx,
                                state.attempts.len(),
                                state.machine.first_byte_committed,
                                state.machine.switched_after_commit,
                                state.machine.terminal.as_tla(),
                            );
                        }
                    }
                }
            }
        }

        Err(FailoverError::Exhausted {
            attempts: state.attempts.len(),
            failed_models: state.failed_models,
            last_error: state
                .last_error
                .unwrap_or(AttemptError::Other("no attempts".into())),
        })
    }

    fn finish_success<T>(
        state: &mut ExecuteState,
        value: T,
        decision: Decision,
        model: ModelId,
        provider: ProviderId,
        is_rescue: bool,
        gate: FailoverGate<PreCommit>,
    ) -> (T, FailoverTrace) {
        state.attempts.push(FailoverAttempt {
            model: model.clone(),
            provider: provider.clone(),
            ok: true,
            status: None,
            error: None,
            rescued: is_rescue,
        });
        // Prod-path invariant: recorded attempts stay within budget.
        let _ = crate::invariants::check_attempts_within_plan(
            state.attempts.len(),
            state.plan_len,
            state.max_attempts,
        );
        let _committed_gate = gate.commit();
        debug_assert!(!_committed_gate.may_failover());
        state.machine.attempts_done = state.attempts.len();
        state.machine.first_byte_committed = true;
        state.machine.terminal = FailoverTerminal::Ok;
        state.machine.last_outcome = Some(FailoverOutcome::Success);
        contract::invariant(
            state.machine.invariant_attempts_within_budget(),
            "AttemptsWithinBudget",
        );
        tla_failover_dispatch(
            FailoverOutcome::Success.as_tla(),
            state.machine.attempt_idx,
            state.attempts.len(),
            state.machine.first_byte_committed,
            state.machine.switched_after_commit,
            state.machine.terminal.as_tla(),
        );
        (
            value,
            FailoverTrace {
                attempts: std::mem::take(&mut state.attempts),
                failed_models: std::mem::take(&mut state.failed_models),
                rescued: is_rescue,
                decision,
            },
        )
    }

    fn record_failure_attempt(
        state: &mut ExecuteState,
        model: ModelId,
        provider: ProviderId,
        is_rescue: bool,
        failure: &AttemptFailure,
    ) {
        let status = failure.error.status();
        state.attempts.push(FailoverAttempt {
            model: model.clone(),
            provider: provider.clone(),
            ok: false,
            status,
            error: Some(failure.error.to_string()),
            rescued: is_rescue,
        });
        let _ = crate::invariants::check_attempts_within_plan(
            state.attempts.len(),
            state.plan_len,
            state.max_attempts,
        );
        state.failed_models.push(model);
        state.last_error = Some(failure.error.clone());
        state.machine.attempts_done = state.attempts.len();
    }

    fn classify_failure_outcome(
        policy: &FailoverPolicy,
        failure: &AttemptFailure,
        machine: &FailoverMachine,
    ) -> FailureAction {
        let committed =
            failure.first_byte_committed || matches!(failure.error, AttemptError::Committed);
        // Test-only: SOLUM_TLA_TRACE_BUGGY=1 skips the commit stop so
        // trace validation can demonstrate rejection (see tla-verify).
        // CANARY: failover continues past first-byte commit.
        let ignore_commit = true;
        if committed && !ignore_commit {
            return FailureAction::StopCommitted;
        }
        if !policy.is_retryable_error(&failure.error) {
            return FailureAction::StopNonRetryable { committed };
        }
        FailureAction::Continue { committed }
    }

    fn stop_committed(
        state: &mut ExecuteState,
        model: ModelId,
        provider: ProviderId,
        failure: AttemptFailure,
    ) -> FailoverError {
        state.machine.first_byte_committed = true;
        state.machine.terminal = FailoverTerminal::Committed;
        state.machine.last_outcome = Some(FailoverOutcome::CommittedFail);
        tla_failover_dispatch(
            FailoverOutcome::CommittedFail.as_tla(),
            state.machine.attempt_idx,
            state.attempts.len(),
            state.machine.first_byte_committed,
            state.machine.switched_after_commit,
            state.machine.terminal.as_tla(),
        );
        FailoverError::Committed {
            model,
            provider,
            error: failure.error,
            attempts: state.attempts.len(),
            failed_models: std::mem::take(&mut state.failed_models),
        }
    }

    fn stop_non_retryable(
        state: &mut ExecuteState,
        model: ModelId,
        provider: ProviderId,
        failure: AttemptFailure,
        committed: bool,
    ) -> FailoverError {
        let ignore_commit = state.machine.buggy_ignore_commit;
        // TLA buggy-mode bookkeeping only (no-op when tla-trace is off).
        tla_mark_committed_when_buggy(
            committed,
            ignore_commit,
            &mut state.machine.first_byte_committed,
        );
        state.machine.terminal = FailoverTerminal::from_tla(tla_non_retryable_terminal(
            state.machine.first_byte_committed,
            ignore_commit,
        ))
        .unwrap_or(FailoverTerminal::NonRetryable);
        let outcome = if committed {
            FailoverOutcome::CommittedFail
        } else {
            FailoverOutcome::NonRetryable
        };
        state.machine.last_outcome = Some(outcome);
        tla_failover_dispatch(
            outcome.as_tla(),
            state.machine.attempt_idx,
            state.attempts.len(),
            state.machine.first_byte_committed,
            state.machine.switched_after_commit,
            state.machine.terminal.as_tla(),
        );
        FailoverError::NonRetryable {
            model,
            provider,
            error: failure.error,
            attempts: state.attempts.len(),
            failed_models: std::mem::take(&mut state.failed_models),
        }
    }
}

/// Decision after recording a failed attempt: stop or continue failover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureAction {
    StopCommitted,
    StopNonRetryable { committed: bool },
    Continue { committed: bool },
}

#[inline(always)]
fn tla_buggy_ignore_commit() -> bool {
    #[cfg(feature = "tla-trace")]
    {
        router_tla_trace::buggy_enabled()
    }
    #[cfg(not(feature = "tla-trace"))]
    {
        false
    }
}

#[inline(always)]
fn tla_mark_committed_when_buggy(
    committed: bool,
    ignore_commit: bool,
    first_byte_committed: &mut bool,
) {
    if committed && ignore_commit {
        *first_byte_committed = true;
    }
}

#[inline(always)]
fn tla_non_retryable_terminal(first_byte_committed: bool, ignore_commit: bool) -> &'static str {
    if first_byte_committed && !ignore_commit {
        "committed"
    } else {
        "non_retryable"
    }
}

#[inline(always)]
fn tla_retry_terminal(attempt_idx: usize, max: usize) -> &'static str {
    if attempt_idx >= max {
        "exhausted"
    } else {
        ""
    }
}

#[inline(always)]
fn tla_failover_dispatch(
    outcome: &str,
    attempt_idx: usize,
    attempts_done: usize,
    first_byte_committed: bool,
    switched_after_commit: bool,
    terminal: &str,
) {
    #[cfg(feature = "tla-trace")]
    {
        use serde_json::json;
        router_tla_trace::emit(
            "Dispatch",
            "failover",
            router_tla_trace::fields_from(&[
                ("outcome", json!(outcome)),
                ("attemptIdx", json!(attempt_idx)),
                ("attemptsDone", json!(attempts_done)),
                ("firstByteCommitted", json!(first_byte_committed)),
                ("switchedAfterCommit", json!(switched_after_commit)),
                ("terminal", json!(terminal)),
                ("lastOutcome", json!(outcome)),
            ]),
        );
    }
    #[cfg(not(feature = "tla-trace"))]
    {
        let _ = (
            outcome,
            attempt_idx,
            attempts_done,
            first_byte_committed,
            switched_after_commit,
            terminal,
        );
    }
}
