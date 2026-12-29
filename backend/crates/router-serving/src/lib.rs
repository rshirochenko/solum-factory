//! Serving-layer turn loop and dispatch orchestration.
//!
//! Turn precedence (subset of `docs/PROXY_TURN_LOOP.md`):
//! 1. `force_model` override
//! 2. Sticky session pin reuse / invalidate
//! 3. Basic cost gate (prefer/cap cheaper arms + escalation floor)
//! 4. [`router_core::Strategy::route`] and optional pin persist

pub mod codex_recovery;
pub mod cost_gate;
pub mod count_tokens;
pub mod cross_family_attempt;
pub mod dispatch_error;
pub mod empty_completion;
pub mod error;
pub mod failover;
pub mod failover_machine;
pub mod force;
pub mod handover;
pub mod invariants;
pub mod model_quirks;
pub mod ordinal_tail_shadow;
pub mod same_binding_retry;
pub mod session_escalation;
pub mod session_pins;
pub mod turn;
pub mod turn_route;
pub mod types;

pub use codex_recovery::{
    attempt_is_codex_credential_refusal, is_codex_credential_refusal, is_codex_quota_error_type,
    CODEX_QUOTA_ERROR_TYPES,
};
pub use cost_gate::{apply_cost_gate, CostGateOutcome};
pub use count_tokens::{
    count_tokens_is_routing_model, count_tokens_should_fallback, count_tokens_upstream_ruled_out,
    gateway_providers_from, local_count_tokens_estimate, plan_count_tokens, CountTokensPlan,
    COUNT_TOKENS_BYTES_PER_TOKEN, COUNT_TOKENS_UPSTREAM_BUDGET,
};
pub use dispatch_error::{classify_translate_error, DispatchErrorClass, DispatchErrorKind};
pub use empty_completion::{
    attempt_failure_from_empty_completion, classify_native_conversation_attempt,
    reject_empty_openai_chat_completion, validate_native_responses_settlement_buffered,
    validate_native_responses_settlement_event, validate_responses_settlement_buffered,
    NativeConversationAttemptOutcome,
};
pub use error::ServingError;
pub use failover::{
    attempt_budget, build_failover_plan, classify_status, normalize_max_attempts, AttemptError,
    AttemptFailure, Committed, FailoverAttempt, FailoverClass, FailoverError, FailoverExecutor,
    FailoverGate, FailoverPlan, FailoverPolicy, FailoverTrace, PreCommit,
    DEFAULT_MAX_FAILOVER_ATTEMPTS,
};
pub use failover_machine::{FailoverMachine, FailoverOutcome, FailoverTerminal};
pub use force::resolve_force_model;
pub use invariants::{
    check_attempts_within_plan, check_budget_non_negative, check_pin_consistency, Invariant,
    InvariantStatus, INVARIANT_EVENT,
};
pub use model_quirks::{
    lookup_model_spec, rejects_sampling_params, strip_date_suffix, temperature_or_top_p_only,
    ModelCapability, ModelSpec,
};
pub use ordinal_tail_shadow::{
    compute_ordinal_tail_shadow, normalize_ordinal_group, shadow_json_for_decision,
    shadow_json_for_stay, tier_to_ordinal_group, OrdinalTailShadow,
};
pub use cross_family_attempt::{
    prepare_primary_attempt, ProviderAttemptCache, TranslationEligibilityError,
};
pub use handover::{
    evaluate_summary_response, handover_run_outcome, summary_truncated_stop_reason,
    HandoverSummaryError, HandoverSummaryOutcome, TRUNCATED_STOP_REASONS,
};
pub use same_binding_retry::{
    accept_retry_delay, retry_deadline, retry_expired, wait_fits_before_deadline,
    SAME_BINDING_RETRY_BUDGET,
};
pub use router_core::{InvalidationBus, NoopInvalidationBus};
pub use session_pins::{
    persist_escalated_session_pin, refresh_pin, routing_applied, write_new_pin,
    EscalatedPinContext, PIN_SESSION_TTL,
};
pub use turn::TurnRouter;
pub use turn_route::{CooldownProbeRelease, OverloadProbe, TurnRoute};
pub use types::{CostGatePolicy, TurnDecision, TurnRequest, TurnSource};
