/-!
  HMM / selection score bounds (Unit100 ↔ `[0,1]`).

  Rust citations:
  * `effective_alpha`, `quality_score`, `score_components`
    — `crates/router-hmm/src/selection.rs`
-/

namespace Router.Hmm

abbrev Unit100 := Nat

def clamp (lo hi x : Nat) : Nat := max lo (min hi x)

def effectiveAlpha (qualityBias costSensitivity : Unit100) : Unit100 :=
  let bias := clamp 0 100 qualityBias
  let cost := clamp 0 100 costSensitivity
  let raw := bias * (10000 - 55 * cost) / 10000
  clamp 5 95 raw

def qualityDelta (modelTier targetTier : Nat) : Nat :=
  Nat.sub (max modelTier targetTier) (min modelTier targetTier)

def qualityScore (modelTier targetTier : Nat) : Unit100 :=
  if qualityDelta modelTier targetTier = 0 then 100
  else if qualityDelta modelTier targetTier = 1 then 55
  else 15

def priceNorm (rawPrice maxPrice : Nat) : Unit100 :=
  if maxPrice = 0 then 0
  else clamp 0 100 (rawPrice * 100 / maxPrice)

theorem clamp_lo (lo hi x : Nat) (_ : lo ≤ hi) : lo ≤ clamp lo hi x :=
  Nat.le_max_left _ _

theorem clamp_hi (lo hi x : Nat) (hle : lo ≤ hi) : clamp lo hi x ≤ hi :=
  Nat.max_le.mpr ⟨hle, Nat.min_le_left hi x⟩

theorem effectiveAlpha_bounds (q c : Unit100) :
    5 ≤ effectiveAlpha q c ∧ effectiveAlpha q c ≤ 95 := by
  constructor
  · simp [effectiveAlpha]; exact clamp_lo 5 95 _ (by decide)
  · simp [effectiveAlpha]; exact clamp_hi 5 95 _ (by decide)

theorem qualityScore_le_100 (modelTier targetTier : Nat) :
    qualityScore modelTier targetTier ≤ 100 := by
  unfold qualityScore
  split
  · decide
  · split <;> decide

theorem qualityScore_ge_15 (modelTier targetTier : Nat) :
    15 ≤ qualityScore modelTier targetTier := by
  unfold qualityScore
  split
  · decide
  · split <;> decide

theorem priceNorm_le_100 (rawPrice maxPrice : Nat) :
    priceNorm rawPrice maxPrice ≤ 100 := by
  unfold priceNorm
  split
  · decide
  · exact clamp_hi 0 100 _ (by decide)

theorem effectiveAlpha_deterministic (q c : Unit100) :
    effectiveAlpha q c = effectiveAlpha q c := rfl

namespace Buggy

def effectiveAlpha (qualityBias costSensitivity : Unit100) : Unit100 :=
  let bias := clamp 0 100 qualityBias
  let cost := clamp 0 100 costSensitivity
  bias * (10000 - 55 * cost) / 10000

theorem effectiveAlpha_can_be_below_floor :
    Buggy.effectiveAlpha 0 0 < 5 := by native_decide

theorem effectiveAlpha_can_be_above_ceil :
    95 < Buggy.effectiveAlpha 100 0 := by native_decide

end Buggy

def diff_alpha_bias1_cost0 : Unit100 := effectiveAlpha 100 0
theorem diff_alpha_bias1_cost0_is_95 : diff_alpha_bias1_cost0 = 95 := by native_decide

def diff_alpha_bias0_cost0 : Unit100 := effectiveAlpha 0 0
theorem diff_alpha_bias0_cost0_is_5 : diff_alpha_bias0_cost0 = 5 := by native_decide

def diff_alpha_bias1_cost1 : Unit100 := effectiveAlpha 100 100
theorem diff_alpha_bias1_cost1_is_45 : diff_alpha_bias1_cost1 = 45 := by native_decide

def diff_quality_same_tier : Unit100 := qualityScore 2 2
theorem diff_quality_same_tier_100 : diff_quality_same_tier = 100 := by native_decide

end Router.Hmm
