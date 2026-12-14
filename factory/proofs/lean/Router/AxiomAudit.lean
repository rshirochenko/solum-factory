import Router.Cost
import Router.Failover
import Router.Hmm
import Router.Classifier
import Router.Routing

/-!
  `#print axioms` audit for every public theorem. Allowed axioms are only the
  Lean standard set: `propext`, `Quot.sound`, `Classical.choice` (and none).
-/

-- Cost
#print axioms Router.Cost.usdToMicros_nonneg
#print axioms Router.Cost.usdToMicros_zero_of_nonpos
#print axioms Router.Cost.tokenCostMicros_zero_tokens
#print axioms Router.Cost.tokenCostMicros_mono_tokens
#print axioms Router.Cost.withinBudget_excludes_overspend
#print axioms Router.Cost.debit_preserves
#print axioms Router.Cost.debit_never_overspends
#print axioms Router.Cost.refund_spent_le
#print axioms Router.Cost.refund_preserves
#print axioms Router.Cost.applyOps_preserves
#print axioms Router.Cost.Buggy.usdToMicros_can_be_negative
#print axioms Router.Cost.Buggy.debit_can_overspend
#print axioms Router.Cost.Buggy.withinBudget_keeps_overspend
#print axioms Router.Cost.diff_input_1m_at_1usd_value
#print axioms Router.Cost.diff_estimate_rates_1_and_5_value

-- Failover
#print axioms Router.Failover.normalizeMaxAttempts_ge_one
#print axioms Router.Failover.classifyStatus_total
#print axioms Router.Failover.classifyStatus_429
#print axioms Router.Failover.classifyStatus_503
#print axioms Router.Failover.classifyStatus_408
#print axioms Router.Failover.classifyStatus_400
#print axioms Router.Failover.classifyStatus_401
#print axioms Router.Failover.classifyStatus_200
#print axioms Router.Failover.run_attempts_le_remaining
#print axioms Router.Failover.execute_attempts_bounded
#print axioms Router.Failover.execute_terminates
#print axioms Router.Failover.step_committed
#print axioms Router.Failover.no_switch_after_commit
#print axioms Router.Failover.execute_no_switch_after_commit
#print axioms Router.Failover.orderedDedup_length_le
#print axioms Router.Failover.Buggy.normalize_can_be_zero
#print axioms Router.Failover.Buggy.switches_after_commit
#print axioms Router.Failover.correct_stops_on_committed_retryable
#print axioms Router.Failover.diff_classify_table_ok

-- Hmm
#print axioms Router.Hmm.clamp_lo
#print axioms Router.Hmm.clamp_hi
#print axioms Router.Hmm.effectiveAlpha_bounds
#print axioms Router.Hmm.qualityScore_le_100
#print axioms Router.Hmm.qualityScore_ge_15
#print axioms Router.Hmm.priceNorm_le_100
#print axioms Router.Hmm.effectiveAlpha_deterministic
#print axioms Router.Hmm.Buggy.effectiveAlpha_can_be_below_floor
#print axioms Router.Hmm.Buggy.effectiveAlpha_can_be_above_ceil
#print axioms Router.Hmm.diff_alpha_bias1_cost0_is_95
#print axioms Router.Hmm.diff_alpha_bias0_cost0_is_5
#print axioms Router.Hmm.diff_alpha_bias1_cost1_is_45
#print axioms Router.Hmm.diff_quality_same_tier_100

-- Classifier
#print axioms Router.Classifier.costSensitivity_le_100
#print axioms Router.Classifier.adjustShort_le_100
#print axioms Router.Classifier.adjustImages_le
#print axioms Router.Classifier.latencySensitivity_le_100
#print axioms Router.Classifier.confidenceScore_le_95
#print axioms Router.Classifier.confidenceBody_ge_55
#print axioms Router.Classifier.confidenceScore_ge_55
#print axioms Router.Classifier.complexityFromScore_total
#print axioms Router.Classifier.Buggy.confidence_can_exceed_95
#print axioms Router.Classifier.diff_short_chat_confidence_70
#print axioms Router.Classifier.diff_low_cost_sens_75

-- Routing
#print axioms Router.Routing.targetTier_total
#print axioms Router.Routing.effortFor_total
#print axioms Router.Routing.targetTier_deterministic
#print axioms Router.Routing.effortFor_deterministic
#print axioms Router.Routing.tierRank_bounded
#print axioms Router.Routing.meetsEscalationFloor_unknown
#print axioms Router.Routing.meetsEscalationFloor_high_rejects_low
#print axioms Router.Routing.meetsEscalationFloor_high_keeps_high
#print axioms Router.Routing.Buggy.targetTier_not_faithful
#print axioms Router.Routing.Buggy.floor_ignores_escalation
#print axioms Router.Routing.diff_target_high
#print axioms Router.Routing.diff_effort_mid
#print axioms Router.Routing.diff_rank_mid
