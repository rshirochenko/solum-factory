/-!
  Totality and determinism of small routing decision maps.

  Rust citations:
  * `target_tier`, `effort_for` — `crates/router-hmm/src/selection.rs`
  * `tier_rank`, `meets_escalation_floor` — `crates/router-serving/src/cost_gate.rs`
-/

namespace Router.Routing

inductive Complexity where
  | low | mid | high
  deriving DecidableEq, Repr

inductive Tier where
  | unknown | low | mid | high
  deriving DecidableEq, Repr

inductive Effort where
  | low | medium | high
  deriving DecidableEq, Repr

def targetTier : Complexity → Tier
  | .low => .low
  | .mid => .mid
  | .high => .high

def effortFor : Complexity → Effort
  | .low => .low
  | .mid => .medium
  | .high => .high

def tierRank : Tier → Nat
  | .unknown => 0
  | .low => 1
  | .mid => 2
  | .high => 3

def meetsEscalationFloor (modelTier floor : Tier) : Bool :=
  match floor with
  | .unknown => true
  | _ => decide (tierRank modelTier ≥ tierRank floor)

/-! ### Theorems -/

theorem targetTier_total (c : Complexity) : ∃ t : Tier, targetTier c = t := ⟨_, rfl⟩

theorem effortFor_total (c : Complexity) : ∃ e : Effort, effortFor c = e := ⟨_, rfl⟩

theorem targetTier_deterministic (c : Complexity) : targetTier c = targetTier c := rfl

theorem effortFor_deterministic (c : Complexity) : effortFor c = effortFor c := rfl

theorem tierRank_bounded (t : Tier) : tierRank t ≤ 3 := by
  cases t <;> decide

theorem meetsEscalationFloor_unknown (modelTier : Tier) :
    meetsEscalationFloor modelTier .unknown = true := rfl

theorem meetsEscalationFloor_high_rejects_low :
    meetsEscalationFloor .low .high = false := by native_decide

theorem meetsEscalationFloor_high_keeps_high :
    meetsEscalationFloor .high .high = true := by native_decide

/-! ### Buggy variants -/

namespace Buggy

def targetTier : Complexity → Tier
  | _ => .low

theorem targetTier_not_faithful :
    Buggy.targetTier .high ≠ Router.Routing.targetTier .high := by
  native_decide

def meetsEscalationFloor (_modelTier _floor : Tier) : Bool := true

theorem floor_ignores_escalation :
    Buggy.meetsEscalationFloor .low .high = true ∧
      Router.Routing.meetsEscalationFloor .low .high = false := by
  native_decide

end Buggy

theorem diff_target_high : targetTier .high = .high := rfl
theorem diff_effort_mid : effortFor .mid = .medium := rfl
theorem diff_rank_mid : tierRank .mid = 2 := rfl

end Router.Routing
