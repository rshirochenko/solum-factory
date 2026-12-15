//! Failover / rescue orchestration (pre-first-byte only).
//!
//! # Pre-first-byte boundary
//!
//! Failover is only safe **before** any response byte (or SSE chunk) has been
//! committed to the downstream client. Once the first byte is committed, the
//! executor refuses further candidate switches and surfaces
//! [`FailoverError::Committed`] (or returns the terminal dispatch error).
//!
//! Dispatch closures must set [`AttemptFailure::first_byte_committed`] when the
//! upstream stream/body has already been forwarded.

use std::future::Future;
use std::marker::PhantomData;

use router_core::{contract, Catalog, Decision, ModelId, ProviderId, RoutingMetadata};
use thiserror::Error;

use crate::failover_machine::{FailoverMachine, FailoverOutcome, FailoverTerminal};

/// Marker: no client-visible byte has been committed — failover is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PreCommit;

/// Marker: at least one client-visible byte was committed — failover forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Committed;

/// Typestate gate for the pre-first-byte failover boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FailoverGate<P> {
    _phase: PhantomData<P>,
}

impl FailoverGate<PreCommit> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            _phase: PhantomData,
        }
    }

    #[must_use]
    pub const fn may_failover(&self) -> bool {
        true
    }

    /// Transition to the committed phase (illegal to switch candidates after).
    #[must_use]
    pub const fn commit(self) -> FailoverGate<Committed> {
        FailoverGate {
            _phase: PhantomData,
        }
    }
}

impl Default for FailoverGate<PreCommit> {
    fn default() -> Self {
        Self::new()
    }
}

impl FailoverGate<Committed> {
    #[must_use]
    pub const fn may_failover(&self) -> bool {
        false
    }
}

/// Default maximum dispatch attempts (primary + fallbacks + rescue).
pub const DEFAULT_MAX_FAILOVER_ATTEMPTS: usize = 3;

/// Clamp a raw max-attempts knob to at least one dispatch.
#[cfg_attr(kani, kani::requires(true))]
#[cfg_attr(kani, kani::ensures(|result| *result >= 1))]
pub fn normalize_max_attempts(max_attempts: usize) -> usize {
    let result = max_attempts.max(1);
    contract::ensures(
        contract::failover::normalize_max_attempts_post(result),
        "normalize_max_attempts >= 1",
    );
    result
}

/// How many candidates the executor may try: `min(policy, plan length)`.
#[cfg_attr(kani, kani::requires(true))]
#[cfg_attr(
    kani,
    kani::ensures(|result| {
        *result <= candidate_count && *result <= normalize_max_attempts(max_attempts)
    })
)]
pub fn attempt_budget(max_attempts: usize, candidate_count: usize) -> usize {
    let result = normalize_max_attempts(max_attempts).min(candidate_count);
    contract::ensures(
        contract::failover::attempt_budget_post(result, max_attempts, candidate_count),
        "attempt_budget within plan and policy",
    );
    result
}

/// Classify an HTTP status for failover eligibility (pure; total on `u16`).
pub fn classify_status(status: u16) -> FailoverClass {
    match status {
        429 | 408 | 500..=599 => FailoverClass::Retryable,
        400 | 401 | 403 => FailoverClass::NonRetryable,
        402 | 404..=407 | 409..=499 => FailoverClass::NonRetryable,
        _ => FailoverClass::NonRetryable,
    }
}

/// Classification of a dispatch failure for failover eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailoverClass {
    /// May try the next eligible candidate / provider.
    Retryable,
    /// Stop immediately (client/auth/validation errors).
    NonRetryable,
}

/// Policy knobs for failover classification and attempt budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverPolicy {
    /// Hard cap on dispatch attempts (including primary).
    pub max_attempts: usize,
}

impl Default for FailoverPolicy {
    fn default() -> Self {
        Self {
            max_attempts: DEFAULT_MAX_FAILOVER_ATTEMPTS,
        }
    }
}

impl FailoverPolicy {
    pub fn new(max_attempts: usize) -> Self {
        Self {
            max_attempts: normalize_max_attempts(max_attempts),
        }
    }

    /// Classify an HTTP status for failover.
    ///
    /// Retryable: 429, 5xx, and gateway-ish timeouts represented as 408/504.
    /// Non-retryable: 400, 401, 403, and other 4xx.
    pub fn classify_status(&self, status: u16) -> FailoverClass {
        classify_status(status)
    }

    /// Classify a typed [`AttemptError`].
    pub fn classify_error(&self, error: &AttemptError) -> FailoverClass {
        match error {
            AttemptError::Status { status, .. } => self.classify_status(*status),
            AttemptError::Timeout | AttemptError::Network(_) => FailoverClass::Retryable,
            AttemptError::Committed | AttemptError::Other(_) => FailoverClass::NonRetryable,
        }
    }

    pub fn is_retryable_status(&self, status: u16) -> bool {
        matches!(self.classify_status(status), FailoverClass::Retryable)
    }

    pub fn is_retryable_error(&self, error: &AttemptError) -> bool {
        matches!(self.classify_error(error), FailoverClass::Retryable)
    }
}

/// Typed dispatch failure used by [`FailoverExecutor`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AttemptError {
    #[error("upstream status {status}: {message}")]
    Status { status: u16, message: String },

    #[error("upstream timeout")]
    Timeout,

    #[error("upstream network error: {0}")]
    Network(String),

    /// First byte already committed — failover is forbidden.
    #[error("response already committed; failover forbidden")]
    Committed,

    #[error("{0}")]
    Other(String),
}

impl AttemptError {
    pub fn from_status(status: u16, message: impl Into<String>) -> Self {
        Self::Status {
            status,
            message: message.into(),
        }
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            Self::Timeout => Some(504),
            Self::Committed => None,
            Self::Network(_) | Self::Other(_) => None,
        }
    }
}

/// Failure returned by a dispatch attempt, including commit state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptFailure {
    pub error: AttemptError,
    /// When true, the executor must not switch candidates.
    pub first_byte_committed: bool,
}

impl AttemptFailure {
    pub fn new(error: AttemptError) -> Self {
        Self {
            error,
            first_byte_committed: false,
        }
    }

    pub fn committed(error: AttemptError) -> Self {
        Self {
            error,
            first_byte_committed: true,
        }
    }
}

impl From<AttemptError> for AttemptFailure {
    fn from(error: AttemptError) -> Self {
        Self::new(error)
    }
}

/// One recorded dispatch attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct FailoverAttempt {
    pub model: ModelId,
    pub provider: ProviderId,
    pub ok: bool,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub rescued: bool,
}

/// Trace produced by a successful or exhausted failover run.
#[derive(Debug, Clone, PartialEq)]
pub struct FailoverTrace {
    pub attempts: Vec<FailoverAttempt>,
    pub failed_models: Vec<ModelId>,
    /// True when the winning decision was the dedicated rescue candidate.
    pub rescued: bool,
    pub decision: Decision,
}

impl FailoverTrace {
    pub fn attempt_count(&self) -> usize {
        self.attempts.len()
    }
}

/// Ordered failover plan: primary → fallbacks → optional rescue.
#[derive(Debug, Clone, PartialEq)]
pub struct FailoverPlan {
    pub primary: Decision,
    pub fallbacks: Vec<Decision>,
    pub rescue: Option<Decision>,
}

impl FailoverPlan {
    pub fn new(primary: Decision) -> Self {
        Self {
            primary,
            fallbacks: Vec::new(),
            rescue: None,
        }
    }

    pub fn with_fallbacks(mut self, fallbacks: Vec<Decision>) -> Self {
        self.fallbacks = fallbacks;
        self
    }

    pub fn with_rescue(mut self, rescue: Option<Decision>) -> Self {
        self.rescue = rescue;
        self
    }

    /// Flatten into attempt order (primary, fallbacks, rescue), de-duplicating
    /// identical provider+model pairs.
    pub fn ordered_candidates(&self) -> Vec<(Decision, bool)> {
        let mut out = Vec::new();
        let mut seen = Vec::new();
        let push = |out: &mut Vec<(Decision, bool)>,
                    seen: &mut Vec<(router_core::ProviderId, router_core::ModelId)>,
                    decision: Decision,
                    rescued: bool| {
            let key = (decision.provider.clone(), decision.model.clone());
            if seen.iter().any(|s| s == &key) {
                return;
            }
            seen.push(key);
            out.push((decision, rescued));
        };

        push(&mut out, &mut seen, self.primary.clone(), false);
        for fb in &self.fallbacks {
            push(&mut out, &mut seen, fb.clone(), false);
        }
        if let Some(rescue) = &self.rescue {
            push(&mut out, &mut seen, rescue.clone(), true);
        }
        out
    }
}

/// Build a [`FailoverPlan`] from a primary decision and remaining candidates.
///
/// Fallbacks prefer **different providers** first (sibling rescue style), then
/// same-provider alternatives. An optional `rescue_model` is appended last and
/// marked as the rescue arm.
pub fn build_failover_plan(
    catalog: &dyn Catalog,
    primary: Decision,
    candidate_models: &[String],
    preferred_provider: Option<&str>,
    rescue_model: Option<&str>,
) -> FailoverPlan {
    let mut other_provider = Vec::new();
    let mut same_provider = Vec::new();

    for model_id in candidate_models {
        if model_id == primary.model.as_str() {
            continue;
        }
        let Some(model) = catalog.by_id(model_id) else {
            continue;
        };
        let Some(binding) = model.binding_preferring(preferred_provider) else {
            continue;
        };
        let decision = Decision {
            provider: binding.provider.clone(),
            model: model.id.clone().into(),
            effort: primary.effort.clone(),
            reason: format!("failover:{}", primary.reason),
            metadata: Some(RoutingMetadata {
                strategy: primary.metadata.as_ref().and_then(|m| m.strategy.clone()),
                policy_group: Some("failover".into()),
                paired_model: None,
                paired_provider: None,
                candidate_models: candidate_models.to_vec(),
                classifier_predicted_label: None,
                classifier_probabilities: None,
                escalation: None,
            }),
        };
        if binding.provider == primary.provider {
            same_provider.push(decision);
        } else {
            other_provider.push(decision);
        }
    }

    let mut fallbacks = other_provider;
    fallbacks.append(&mut same_provider);

    let rescue = rescue_model.and_then(|model_id| {
        let model = catalog.by_id(model_id)?;
        let binding = model.binding_preferring(preferred_provider)?;
        Some(Decision {
            provider: binding.provider.clone(),
            model: model.id.clone().into(),
            effort: primary.effort.clone(),
            reason: format!("rescue:{}", primary.reason),
            metadata: Some(RoutingMetadata {
                strategy: primary.metadata.as_ref().and_then(|m| m.strategy.clone()),
                policy_group: Some("rescue".into()),
                paired_model: None,
                paired_provider: None,
                candidate_models: candidate_models.to_vec(),
                classifier_predicted_label: None,
                classifier_probabilities: None,
                escalation: None,
            }),
        })
    });

    FailoverPlan {
        primary,
        fallbacks,
        rescue,
    }
}

/// Errors returned when failover cannot produce a successful decision.
#[derive(Debug, Error)]
pub enum FailoverError {
    #[error("failover exhausted after {attempts} attempt(s); last error: {last_error}")]
    Exhausted {
        attempts: usize,
        failed_models: Vec<ModelId>,
        last_error: AttemptError,
    },

    #[error("non-retryable upstream error on {model}: {error}")]
    NonRetryable {
        model: ModelId,
        provider: ProviderId,
        error: AttemptError,
        attempts: usize,
        failed_models: Vec<ModelId>,
    },

    /// First byte was committed; candidate switching is forbidden.
    #[error("failover forbidden after first byte committed on {model}: {error}")]
    Committed {
        model: ModelId,
        provider: ProviderId,
        error: AttemptError,
        attempts: usize,
        failed_models: Vec<ModelId>,
    },

    #[error("failover plan has no candidates")]
    EmptyPlan,
}

impl FailoverError {
    pub fn attempts(&self) -> usize {
        match self {
            Self::Exhausted { attempts, .. }
            | Self::NonRetryable { attempts, .. }
            | Self::Committed { attempts, .. } => *attempts,
            Self::EmptyPlan => 0,
        }
    }

    pub fn failed_models(&self) -> &[ModelId] {
        match self {
            Self::Exhausted { failed_models, .. }
            | Self::NonRetryable { failed_models, .. }
            | Self::Committed { failed_models, .. } => failed_models,
            Self::EmptyPlan => &[],
        }
    }

    pub fn last_error(&self) -> Option<&AttemptError> {
        match self {
            Self::Exhausted { last_error, .. }
            | Self::NonRetryable {
                error: last_error, ..
            }
            | Self::Committed {
                error: last_error, ..
            } => Some(last_error),
            Self::EmptyPlan => None,
        }
    }
}

/// Executes ordered failover / rescue attempts via an async dispatch closure.
#[derive(Debug, Clone, Default)]
pub struct FailoverExecutor {
    pub policy: FailoverPolicy,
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
        let mut attempts = Vec::new();
        let mut failed_models = Vec::new();
        let mut last_error: Option<AttemptError> = None;

        // Typestate gate (#88) + explicit TLA FailoverMachine (#66).
        let gate = FailoverGate::<PreCommit>::new();
        let mut machine = FailoverMachine::new(max.max(1));
        machine.buggy_ignore_commit = tla_buggy_ignore_commit();

        for (decision, is_rescue) in candidates.into_iter().take(max) {
            let model = decision.model.clone();
            let provider = decision.provider.clone();

            if machine.first_byte_committed {
                machine.switched_after_commit = true;
            }

            match dispatch(decision.clone(), is_rescue).await {
                Ok(value) => {
                    attempts.push(FailoverAttempt {
                        model: model.clone(),
                        provider: provider.clone(),
                        ok: true,
                        status: None,
                        error: None,
                        rescued: is_rescue,
                    });
                    // Prod-path invariant: recorded attempts stay within budget.
                    let _ = crate::invariants::check_attempts_within_plan(
                        attempts.len(),
                        plan_len,
                        self.policy.max_attempts,
                    );
                    let _committed_gate = gate.commit();
                    debug_assert!(!_committed_gate.may_failover());
                    machine.attempts_done = attempts.len();
                    machine.first_byte_committed = true;
                    machine.terminal = FailoverTerminal::Ok;
                    machine.last_outcome = Some(FailoverOutcome::Success);
                    contract::invariant(
                        machine.invariant_attempts_within_budget(),
                        "AttemptsWithinBudget",
                    );
                    tla_failover_dispatch(
                        FailoverOutcome::Success.as_tla(),
                        machine.attempt_idx,
                        attempts.len(),
                        machine.first_byte_committed,
                        machine.switched_after_commit,
                        machine.terminal.as_tla(),
                    );
                    let trace = FailoverTrace {
                        attempts,
                        failed_models,
                        rescued: is_rescue,
                        decision,
                    };
                    return Ok((value, trace));
                }
                Err(failure) => {
                    let status = failure.error.status();
                    attempts.push(FailoverAttempt {
                        model: model.clone(),
                        provider: provider.clone(),
                        ok: false,
                        status,
                        error: Some(failure.error.to_string()),
                        rescued: is_rescue,
                    });
                    let _ = crate::invariants::check_attempts_within_plan(
                        attempts.len(),
                        plan_len,
                        self.policy.max_attempts,
                    );
                    failed_models.push(model.clone());
                    last_error = Some(failure.error.clone());
                    machine.attempts_done = attempts.len();

                    let committed = failure.first_byte_committed
                        || matches!(failure.error, AttemptError::Committed);
                    // Test-only: SOLUM_TLA_TRACE_BUGGY=1 skips the commit stop so
                    // trace validation can demonstrate rejection (see tla-verify).
                    let ignore_commit = machine.buggy_ignore_commit;
                    if committed && !ignore_commit {
                        machine.first_byte_committed = true;
                        machine.terminal = FailoverTerminal::Committed;
                        machine.last_outcome = Some(FailoverOutcome::CommittedFail);
                        tla_failover_dispatch(
                            FailoverOutcome::CommittedFail.as_tla(),
                            machine.attempt_idx,
                            attempts.len(),
                            machine.first_byte_committed,
                            machine.switched_after_commit,
                            machine.terminal.as_tla(),
                        );
                        return Err(FailoverError::Committed {
                            model,
                            provider,
                            error: failure.error,
                            attempts: attempts.len(),
                            failed_models,
                        });
                    }
                    // TLA buggy-mode bookkeeping only (no-op when tla-trace is off).
                    tla_mark_committed_when_buggy(
                        committed,
                        ignore_commit,
                        &mut machine.first_byte_committed,
                    );

                    if !self.policy.is_retryable_error(&failure.error) {
                        machine.terminal = FailoverTerminal::from_tla(tla_non_retryable_terminal(
                            machine.first_byte_committed,
                            ignore_commit,
                        ))
                        .unwrap_or(FailoverTerminal::NonRetryable);
                        let outcome = if committed {
                            FailoverOutcome::CommittedFail
                        } else {
                            FailoverOutcome::NonRetryable
                        };
                        machine.last_outcome = Some(outcome);
                        tla_failover_dispatch(
                            outcome.as_tla(),
                            machine.attempt_idx,
                            attempts.len(),
                            machine.first_byte_committed,
                            machine.switched_after_commit,
                            machine.terminal.as_tla(),
                        );
                        return Err(FailoverError::NonRetryable {
                            model,
                            provider,
                            error: failure.error,
                            attempts: attempts.len(),
                            failed_models,
                        });
                    }

                    // continue to next candidate (or exhausted after loop)
                    machine.attempt_idx = machine.attempt_idx.saturating_add(1);
                    machine.terminal =
                        FailoverTerminal::from_tla(tla_retry_terminal(machine.attempt_idx, max))
                            .unwrap_or(FailoverTerminal::Exhausted);
                    let outcome = if committed {
                        FailoverOutcome::CommittedFail
                    } else {
                        FailoverOutcome::Retryable
                    };
                    machine.last_outcome = Some(outcome);
                    contract::invariant(
                        machine.invariant_attempts_within_budget(),
                        "AttemptsWithinBudget",
                    );
                    tla_failover_dispatch(
                        outcome.as_tla(),
                        machine.attempt_idx,
                        attempts.len(),
                        machine.first_byte_committed,
                        machine.switched_after_commit,
                        machine.terminal.as_tla(),
                    );
                }
            }
        }

        Err(FailoverError::Exhausted {
            attempts: attempts.len(),
            failed_models,
            last_error: last_error.unwrap_or(AttemptError::Other("no attempts".into())),
        })
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::StaticCatalog;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn decision(provider: &str, model: &str) -> Decision {
        Decision::new(provider, model, "test")
    }

    #[test]
    fn failover_gate_typestate_blocks_after_commit() {
        let pre = FailoverGate::<PreCommit>::new();
        assert!(pre.may_failover());
        let committed = pre.commit();
        assert!(!committed.may_failover());
    }

    #[test]
    fn classifies_retryable_and_non_retryable_statuses() {
        let policy = FailoverPolicy::default();
        assert!(policy.is_retryable_status(429));
        assert!(policy.is_retryable_status(408));
        assert!(policy.is_retryable_status(503));
        assert!(policy.is_retryable_status(529));
        assert!(policy.is_retryable_status(500));
        assert!(!policy.is_retryable_status(400));
        assert!(!policy.is_retryable_status(401));
        assert!(!policy.is_retryable_status(402));
        assert!(!policy.is_retryable_status(403));
        assert!(!policy.is_retryable_status(404));
        assert!(!policy.is_retryable_status(418));
        assert_eq!(policy.classify_status(400), FailoverClass::NonRetryable);
        assert_eq!(policy.classify_status(429), FailoverClass::Retryable);
    }

    #[test]
    fn classifies_timeout_and_network_as_retryable() {
        let policy = FailoverPolicy::default();
        assert!(policy.is_retryable_error(&AttemptError::Timeout));
        assert!(policy.is_retryable_error(&AttemptError::Network("reset".into())));
        assert!(!policy.is_retryable_error(&AttemptError::from_status(400, "bad")));
        assert!(!policy.is_retryable_error(&AttemptError::Committed));
    }

    #[test]
    fn attempt_error_status_mapping() {
        assert_eq!(AttemptError::from_status(503, "down").status(), Some(503));
        assert_eq!(AttemptError::Timeout.status(), Some(504));
        assert_eq!(AttemptError::Committed.status(), None);
        assert_eq!(AttemptError::Network("x".into()).status(), None);
        assert_eq!(AttemptError::Other("x".into()).status(), None);
    }

    #[tokio::test]
    async fn primary_success_records_one_attempt() {
        let exec = FailoverExecutor::default();
        let plan = FailoverPlan::new(decision("openai", "gpt-4.1-mini"));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();

        let (value, trace) = exec
            .execute(&plan, move |d, rescued| {
                let calls_c = calls_c.clone();
                async move {
                    calls_c.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(d.model, "gpt-4.1-mini");
                    assert!(!rescued);
                    Ok::<_, AttemptFailure>("ok")
                }
            })
            .await
            .expect("success");

        assert_eq!(value, "ok");
        assert_eq!(trace.attempt_count(), 1);
        assert!(trace.failed_models.is_empty());
        assert!(!trace.rescued);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn primary_429_fails_over_to_secondary_provider() {
        let exec = FailoverExecutor::default();
        let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
            .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();

        let (value, trace) = exec
            .execute(&plan, move |d, _| {
                let calls_c = calls_c.clone();
                async move {
                    let n = calls_c.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        assert_eq!(d.provider, "anthropic");
                        Err(AttemptFailure::new(AttemptError::from_status(
                            429,
                            "rate limited",
                        )))
                    } else {
                        assert_eq!(d.provider, "openai");
                        Ok("secondary")
                    }
                }
            })
            .await
            .expect("failover success");

        assert_eq!(value, "secondary");
        assert_eq!(trace.attempt_count(), 2);
        assert_eq!(trace.failed_models, vec!["claude-haiku-4-5".to_string()]);
        assert!(!trace.rescued);
        assert_eq!(trace.decision.model, "gpt-4.1-mini");
    }

    #[tokio::test]
    async fn primary_503_fails_over_to_rescue_model() {
        let exec = FailoverExecutor::default();
        let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
            .with_rescue(Some(decision("openai", "gpt-4.1-nano")));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();

        let (value, trace) = exec
            .execute(&plan, move |d, rescued| {
                let calls_c = calls_c.clone();
                async move {
                    let n = calls_c.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        assert!(!rescued);
                        Err(AttemptFailure::new(AttemptError::from_status(
                            503,
                            "unavailable",
                        )))
                    } else {
                        assert!(rescued);
                        assert_eq!(d.model, "gpt-4.1-nano");
                        Ok("rescued")
                    }
                }
            })
            .await
            .expect("rescue success");

        assert_eq!(value, "rescued");
        assert!(trace.rescued);
        assert_eq!(trace.attempt_count(), 2);
        assert_eq!(trace.decision.model, "gpt-4.1-nano");
    }

    #[tokio::test]
    async fn non_retryable_400_stops_immediately() {
        let exec = FailoverExecutor::default();
        let plan = FailoverPlan::new(decision("openai", "gpt-4.1-mini"))
            .with_fallbacks(vec![decision("anthropic", "claude-haiku-4-5")]);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();

        let err = exec
            .execute(&plan, move |_, _| {
                let calls_c = calls_c.clone();
                async move {
                    calls_c.fetch_add(1, Ordering::SeqCst);
                    Err::<&str, _>(AttemptFailure::new(AttemptError::from_status(
                        400,
                        "bad request",
                    )))
                }
            })
            .await
            .expect_err("must stop");

        match err {
            FailoverError::NonRetryable {
                error: AttemptError::Status { status: 400, .. },
                attempts: 1,
                ..
            } => {}
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn exhausted_candidates_returns_typed_error() {
        let exec = FailoverExecutor::new(FailoverPolicy::new(2));
        let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
            .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);

        let err = exec
            .execute(&plan, move |_, _| async move {
                Err::<(), _>(AttemptFailure::new(AttemptError::from_status(503, "down")))
            })
            .await
            .expect_err("exhausted");

        match &err {
            FailoverError::Exhausted {
                attempts: 2,
                failed_models,
                last_error: AttemptError::Status { status: 503, .. },
            } => {
                assert_eq!(
                    failed_models,
                    &["claude-haiku-4-5".to_string(), "gpt-4.1-mini".to_string()]
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(err.attempts(), 2);
        assert_eq!(
            err.failed_models(),
            &["claude-haiku-4-5".to_string(), "gpt-4.1-mini".to_string()]
        );
        assert!(matches!(
            err.last_error(),
            Some(AttemptError::Status { status: 503, .. })
        ));
        assert_eq!(FailoverError::EmptyPlan.attempts(), 0);
        assert!(FailoverError::EmptyPlan.failed_models().is_empty());
        assert!(FailoverError::EmptyPlan.last_error().is_none());
    }

    #[tokio::test]
    async fn refuses_failover_after_first_byte_committed() {
        let exec = FailoverExecutor::default();
        let plan = FailoverPlan::new(decision("anthropic", "claude-haiku-4-5"))
            .with_fallbacks(vec![decision("openai", "gpt-4.1-mini")]);

        let err = exec
            .execute(&plan, move |_, _| async move {
                Err::<(), _>(AttemptFailure::committed(AttemptError::from_status(
                    503,
                    "mid-stream",
                )))
            })
            .await
            .expect_err("committed");

        assert!(matches!(err, FailoverError::Committed { attempts: 1, .. }));
    }

    #[test]
    fn build_plan_prefers_other_provider_fallbacks() {
        let primary = decision("anthropic", "claude-haiku-4-5");
        let candidates = vec![
            "claude-haiku-4-5".into(),
            "claude-sonnet-4-5".into(),
            "gpt-4.1-mini".into(),
        ];
        let plan = build_failover_plan(&StaticCatalog, primary, &candidates, None, None);
        assert_eq!(plan.fallbacks[0].provider, "openai");
        assert_eq!(plan.fallbacks[0].model, "gpt-4.1-mini");
        assert_eq!(plan.fallbacks[1].provider, "anthropic");
        assert_eq!(plan.fallbacks[1].model, "claude-sonnet-4-5");
    }

    #[test]
    fn normalize_max_attempts_never_zero() {
        assert_eq!(normalize_max_attempts(0), 1);
        assert_eq!(normalize_max_attempts(3), 3);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn normalize_max_attempts_ge_one() {
        let n: usize = kani::any();
        assert!(normalize_max_attempts(n) >= 1);
    }

    #[kani::proof_for_contract(normalize_max_attempts)]
    fn check_normalize_max_attempts_contract() {
        let _ = normalize_max_attempts(kani::any());
    }

    #[kani::proof]
    fn attempt_budget_within_plan() {
        let max_attempts: usize = kani::any();
        let candidate_count: usize = kani::any();
        let budget = attempt_budget(max_attempts, candidate_count);
        assert!(budget <= candidate_count);
        assert!(budget <= normalize_max_attempts(max_attempts));
    }

    #[kani::proof_for_contract(attempt_budget)]
    fn check_attempt_budget_contract() {
        let _ = attempt_budget(kani::any(), kani::any());
    }

    #[kani::proof]
    fn classify_status_is_total() {
        let status: u16 = kani::any();
        let class = classify_status(status);
        match class {
            FailoverClass::Retryable | FailoverClass::NonRetryable => {}
        }
    }
}
