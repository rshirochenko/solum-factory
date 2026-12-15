/-!
  Faithful models of cost / budget accounting for the Weave Router.

  Rust citations:
  * `usd_to_micros`, `Pricing::input_cost_micros`, `Pricing::output_cost_micros`
    — `crates/router-core/src/catalog/pricing.rs`
  * budget filter in `apply_cost_gate` — `crates/router-serving/src/cost_gate.rs`
  * No shared mutable debit/refund ledger in the self-hosted runtime yet;
    `Ledger` is the policy any such ledger must obey for all sequences.
-/

namespace Router.Cost

def usdToMicros (usdMicrosCandidate : Int) : Nat :=
  if usdMicrosCandidate ≤ 0 then 0 else usdMicrosCandidate.toNat

def tokenCostMicros (rateUsdPer1m tokens : Nat) : Nat :=
  tokens * rateUsdPer1m

def estimateTurnCostMicros (inRate outRate inTokens outTokens : Nat) : Nat :=
  tokenCostMicros inRate inTokens + tokenCostMicros outRate outTokens

def withinBudget (estimate budget : Nat) : Bool :=
  decide (estimate ≤ budget)

structure Ledger where
  limit : Nat
  spent : Nat
  deriving Repr, DecidableEq

def Ledger.ok (ℓ : Ledger) : Prop := ℓ.spent ≤ ℓ.limit

instance (ℓ : Ledger) : Decidable ℓ.ok :=
  inferInstanceAs (Decidable (ℓ.spent ≤ ℓ.limit))

def debit (ℓ : Ledger) (amount : Nat) : Option Ledger :=
  if ℓ.spent + amount ≤ ℓ.limit then
    some { ℓ with spent := ℓ.spent + amount }
  else
    none

def refund (ℓ : Ledger) (amount : Nat) : Ledger :=
  { ℓ with spent := ℓ.spent - min amount ℓ.spent }

inductive LedgerOp where
  | debit (amount : Nat)
  | refund (amount : Nat)

def applyOp (ℓ : Ledger) : LedgerOp → Option Ledger
  | .debit a => debit ℓ a
  | .refund a => some (refund ℓ a)

def applyOps : Ledger → List LedgerOp → Option Ledger
  | ℓ, [] => some ℓ
  | ℓ, op :: rest =>
    match applyOp ℓ op with
    | none => none
    | some ℓ' => applyOps ℓ' rest

theorem usdToMicros_nonneg (x : Int) : (usdToMicros x : Int) ≥ 0 :=
  Int.natCast_nonneg _

theorem usdToMicros_zero_of_nonpos {x : Int} (h : x ≤ 0) : usdToMicros x = 0 := by
  simp [usdToMicros, h]

theorem tokenCostMicros_zero_tokens (rate : Nat) : tokenCostMicros rate 0 = 0 := by
  simp [tokenCostMicros]

theorem tokenCostMicros_mono_tokens (rate t₁ t₂ : Nat) (h : t₁ ≤ t₂) :
    tokenCostMicros rate t₁ ≤ tokenCostMicros rate t₂ := by
  simpa [tokenCostMicros] using Nat.mul_le_mul_right rate h

theorem withinBudget_excludes_overspend {estimate budget : Nat}
    (h : withinBudget estimate budget = true) : estimate ≤ budget := by
  simpa [withinBudget] using h

theorem debit_preserves (ℓ : Ledger) (amount : Nat) {ℓ' : Ledger}
    (h : debit ℓ amount = some ℓ') : ℓ'.ok := by
  unfold debit at h
  by_cases hle : ℓ.spent + amount ≤ ℓ.limit
  · simp [hle] at h
    cases h
    exact hle
  · simp [hle] at h

theorem debit_never_overspends (ℓ : Ledger) (amount : Nat) :
    match debit ℓ amount with
    | some ℓ' => ℓ'.ok
    | none => True := by
  cases h : debit ℓ amount with
  | none => trivial
  | some ℓ' => exact debit_preserves ℓ amount h

theorem refund_spent_le (ℓ : Ledger) (amount : Nat) :
    (refund ℓ amount).spent ≤ ℓ.spent :=
  Nat.sub_le _ _

theorem refund_preserves (ℓ : Ledger) (amount : Nat) (h : ℓ.ok) :
    (refund ℓ amount).ok :=
  Nat.le_trans (refund_spent_le ℓ amount) h

theorem applyOps_preserves (ℓ : Ledger) (ops : List LedgerOp) (h : ℓ.ok) :
    match applyOps ℓ ops with
    | some ℓ' => ℓ'.ok
    | none => True := by
  induction ops generalizing ℓ with
  | nil => simpa [applyOps]
  | cons op rest ih =>
    cases op with
    | debit a =>
      cases hDeb : debit ℓ a with
      | none => simp [applyOps, applyOp, hDeb]
      | some ℓ' =>
        have h' := debit_preserves ℓ a hDeb
        simpa [applyOps, applyOp, hDeb] using ih ℓ' h'
    | refund a =>
      have h' := refund_preserves ℓ a h
      simpa [applyOps, applyOp] using ih (refund ℓ a) h'

namespace Buggy

def usdToMicros (usdMicrosCandidate : Int) : Int := usdMicrosCandidate

theorem usdToMicros_can_be_negative : Buggy.usdToMicros (-1) < 0 := by decide

def debit (ℓ : Ledger) (amount : Nat) : Ledger :=
  { ℓ with spent := ℓ.spent + amount }

theorem debit_can_overspend :
    ¬ (Buggy.debit { limit := 5, spent := 3 } 10).ok := by decide

def withinBudget (_estimate _budget : Nat) : Bool := true

theorem withinBudget_keeps_overspend :
    Buggy.withinBudget 10 3 = true ∧ ¬ (10 ≤ 3) := by decide

end Buggy

def diff_input_1m_at_1usd : Nat := tokenCostMicros 1 1_000_000
theorem diff_input_1m_at_1usd_value : diff_input_1m_at_1usd = 1_000_000 := rfl

def diff_estimate_rates_1_and_5 : Nat :=
  estimateTurnCostMicros 1 5 1_000_000 1_000_000
theorem diff_estimate_rates_1_and_5_value : diff_estimate_rates_1_and_5 = 6_000_000 := rfl

end Router.Cost
